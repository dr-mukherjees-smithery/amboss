//! The Kotlin typed layer: what a shell reads as Kotlin values, each read
//! whole when its bytes are – and what it sends, written from the same
//! values (`kotlin/write.rs`).
//!
//! The layer reads the bytes itself, with no code of `flatc`'s: a reader
//! of its own, private to the file (`_Buffer`, `_Table`, `_Vector`), finds
//! each table, field and vector at the slots the schema gives them and
//! checks every offset, length and string before it reads it, as the Rust
//! reader (`amboss_core::flat`) does – an offset or a length beyond the
//! buffer, a vtable that is none, a field beyond its table, a string not
//! ended by its terminator or not UTF-8 (the JDK's decoder, which refuses
//! what is not instead of replacing it) is refused; tables nest at most 64
//! deep, a buffer holds at most 1 000 000 tables or one per 4 bytes of it,
//! whichever is more, and reads at most 2³¹ bytes in all, the Rust
//! reader's limits. So damaged bytes – an offset
//! pointing back at a table read before, a length past the end – end in an
//! `IllegalArgumentException`, never in a read out of bounds or a stack
//! overflow; a read beyond the buffer the checks would still let through
//! is caught at `fromBytes` and refused alike. A scalar the buffer lacks is
//! `0` (`false`, `0.0`, an enum's first variant), as the Rust writer leaves
//! out a default and its reader takes it. Over that reader the layer
//! writes, per schema type:
//!
//! | schema | Kotlin |
//! |---|---|
//! | table | a `data class` of the same name, a `val` per field (its name lowerCamel); `fromBytes` reads the table a buffer is rooted in |
//! | table without fields | a `data object` |
//! | struct | a `data class` of the same name, read from its bytes inline – each field at its offset, an array a `List` (`ByteArray` of bytes) |
//! | union | a `sealed interface`, its members' classes implementing it; a member this build does not know throws an `IllegalArgumentException` when read |
//! | enum | an `enum class` of the variants, each with its `value`; a value this build does not know throws an `IllegalArgumentException` when read |
//! | newtype | a `@JvmInline value class` of its name over its inner type |
//! | `bool`, `u8` … `u64`, `i8` … `i64`, `f32`, `f64` | `Boolean`, `UByte` … `ULong`, `Byte` … `Long`, `Float`, `Double` – unsigned for an unsigned one |
//! | `Option<T>` | `T?` (a `UInt?` from a scalar's wrapper table) |
//! | `[T]`, a set, a map | `List<T>`, `Set<T>`, `Map<K, V>`, read-only |
//! | tuple | a `data class` of the tuple's table, its items `field0`, `field1`, … – of every size alike |
//! | `()` | `Unit` |
//! | `[ubyte]`, `string` | `ByteArray`, `String` |
//!
//! The helper tables (an `Option`'s wrapper, an entry, `Unit`) are folded
//! into the values that hold them – no class of their own, but for a
//! view's root. A reference the Rust writer always writes – a table, a
//! string, a union, a vector, bytes – and the buffer lacks is a malformed
//! buffer: reading it throws an `IllegalArgumentException`; under an
//! `Option` it is `null`.
//!
//! A withheld type (`#[amboss::withheld]`) overrides `toString` with its
//! name and "withheld" – a union's members, a class each, with the union's
//! –, so no string of it or of what holds it has a value of it.
//!
//! A shell sends its commands, its queries and a view's arguments through
//! the layer too: a function per call writes its message's bytes from the
//! layer's values, through the FlatBuffers Java runtime's
//! `FlatBufferBuilder` (`kotlin/write.rs`). Only the runtime's builder is
//! called, and only what it has had since `flatbuffers-java` 1.12.0 and
//! still has in 25.2.10 (Maven Central's newest): its constructor of a
//! size, `forceDefaults`, `startTable` / `endTable`, `add<Scalar>` of a
//! slot and of a vector's element, `addOffset`, `startVector` /
//! `endVector`, `createString`, `createByteVector`, `createVectorOfTables`,
//! `finish`, `sizedByteArray`. Nothing of the layer checks the runtime's
//! version – flatc's generated Kotlin calls `Constants.FLATBUFFERS_<version>()`
//! and so takes only the runtime of flatc's own version –: the layer
//! compiles against `flatbuffers-java` 1.12.0 or newer, whatever flatc
//! wrote the other shells' code. Reading needs the JDK only.
//!
//! The file names every type of Kotlin's, of Java's and of the runtime's
//! fully qualified (`kotlin.String`, `java.nio.ByteBuffer`,
//! `com.google.flatbuffers.FlatBufferBuilder`), so an app's type may be
//! named `String` or `ByteBuffer`; its own functions, classes and
//! variables are private to the file and begin with `_` and a lower-case
//! letter (its classes with `_` and a capital: `_Table`, which a type of
//! the schema cannot take), and a type that begins with `_`, or a field or
//! a function whose Kotlin name is one of the layer's or only underscores,
//! is refused. A field's name that begins with `_` goes on in upper case
//! (`_hidden` is `_Hidden`), so such a field is taken. Its names follow
//! flatc 25.9.23's Kotlin namer ([`kotlin_type`], [`kotlin_field`]) – but
//! a field's or a function's, which is the app's name in backticks where it
//! is a Kotlin keyword (`` `in` ``) –; the output is the same bytes for the
//! same schema. Bytes are a `ByteArray`,
//! which Kotlin compares by identity: a value holding bytes – a data
//! class, a newtype, a set's element or a map's key – equals only itself.

mod names;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub use names::{kotlin_field, kotlin_type};

use crate::crossing::{CrossingType, Field, Shape, StructLayout};
use crate::emit::{emit_fbs, group};
use crate::files::{WriteError, stem, write};
use crate::mapping::{Mapped, Scalar, Seq};
use crate::refusal::{Language, Refusal, Subject, alike, written};
use crate::walk::{Reading, next_var, origin_doc};
use crate::{Schema, SchemaError};

/// Kotlin's hard keywords: no identifier of the layer may be one bare. A
/// type's name escapes one before its case is converted, as flatc's
/// Kotlin namer does; a field's and a function's take backticks
/// ([`kotlin_field`]).
const HARD_KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
];

/// Members of `Any` a function of the layer's objects may not take: a
/// `toString()` or a `hashCode()` would override one.
const ANY_MEMBERS: &[&str] = &["equals", "hashCode", "toString"];

/// The Kotlin typed layer of the schema, in the package `package`.
///
/// # Errors
/// A name the layer cannot give Kotlin – a field whose property is the
/// layer's own, two fields of one Kotlin name, a function of `Any` –, a
/// package that is no Kotlin package.
pub fn emit_kotlin(schema: &Schema, package: &str) -> Result<String, SchemaError> {
    let (layer, out) = emitted(schema, package);
    written(out, layer.problems, layer.refused)
}

/// The names the layer cannot give Kotlin.
pub(crate) fn refused(schema: &Schema) -> Vec<Refusal> {
    emitted(schema, "").0.refused
}

fn emitted<'s>(schema: &'s Schema, package: &str) -> (Layer<'s>, String) {
    let mut layer = Layer::new(schema);
    layer.check_package(package);
    let mut out = format!(
        "// Generated by Amboss from the app's Rust types: do not edit.\n\
         //\n\
         // The typed layer: it reads the bytes itself, it writes them with\n\
         // flatbuffers-java's FlatBufferBuilder (1.12.0 or newer).\n\
         {SUPPRESSED}\n\
         package {package}\n\
         {HELPERS}"
    );
    let mut sorted: Vec<&CrossingType> = schema.types.iter().collect();
    sorted.sort_by(|a, b| (group(a), &a.name).cmp(&(group(b), &b.name)));
    for crossing in sorted {
        layer.check_type_name(&crossing.name, Subject::beginning(crossing));
        match &crossing.shape {
            Shape::Enum { repr, variants } => {
                out.push_str(&layer.enumeration(crossing, *repr, variants));
            }
            Shape::Union(_) => out.push_str(&layer.union(crossing)),
            Shape::Table(fields) if layer.has_class(&crossing.name) => {
                out.push_str(&layer.table(crossing, fields));
            }
            Shape::Table(_) => {}
            Shape::Struct(layout) => out.push_str(&layer.structure(crossing, layout)),
        }
    }
    let sent = write::Writer::new(schema, &mut layer).emit();
    for (name, representation) in layer.newtypes.clone() {
        layer.check_type_name(&name, Subject::newtype(&name));
        let _ = write!(
            out,
            "\n/** The Rust newtype `{name}`. */\n\
             @kotlin.jvm.JvmInline\n\
             value class {}(val value: {representation}){}\n",
            kotlin_type(&name),
            match schema.withheld.get(&name) {
                Some(withheld) => format!(" {{\n{}}}", prints_its_name(withheld)),
                None => String::new(),
            }
        );
    }
    out.push_str(&sent);
    (layer, out)
}

/// The member of a withheld type that prints the name and no value.
fn prints_its_name(withheld: &str) -> String {
    format!(
        "    override fun toString(): kotlin.String = \"{}(withheld)\"\n",
        kotlin_string(withheld)
    )
}

/// The warnings a generated file gives no cause to act on: a helper, a
/// parameter or a reader a schema leaves unused, the builder's name in a
/// key's closure, the schema's names (`Cover_Painted`, `_writeShelf`).
const SUPPRESSED: &str = "@file:Suppress(\n    \
     \"unused\",\n    \
     \"UNUSED_PARAMETER\",\n    \
     \"UNUSED_VARIABLE\",\n    \
     \"UNUSED_ANONYMOUS_PARAMETER\",\n    \
     \"NAME_SHADOWING\",\n    \
     \"ClassName\",\n    \
     \"FunctionName\",\n    \
     \"LocalVariableName\",\n    \
     \"ObjectPropertyName\",\n    \
     \"RemoveRedundantQualifierName\",\n\
     )\n";

/// The helpers the layer's readers read with: private to the file – its
/// own reader of the bytes, checked as the Rust reader is.
const HELPERS: &str = r#"
/** How deep tables nest in a buffer the layer reads: the Rust reader's limit. */
private const val _mostDepth: kotlin.Int = 64

/**
 * How many tables a buffer holds at least: the Rust reader's limit; a larger
 * buffer holds one per [_smallestTable] bytes.
 */
private const val _mostTables: kotlin.Int = 1_000_000

/**
 * The fewest bytes a table takes – its own offset to its vtable, which no
 * other table shares: the Rust reader's, so a large buffer of small tables
 * is read and reading stays linear in the buffer.
 */
private const val _smallestTable: kotlin.Int = 4

/**
 * How many bytes reading a buffer takes in all – tables, strings and
 * vectors, each counted every time it is read, so a buffer pointing many
 * times at one vector is bounded too: the Rust reader's limit.
 */
private const val _mostApparentSize: kotlin.Long = 1L shl 31

/** Bytes that are no buffer of the schema, refused for [reason]. */
private fun _malformed(reason: kotlin.String): kotlin.IllegalArgumentException =
    kotlin.IllegalArgumentException("malformed FlatBuffer: $reason")

/**
 * What [read] reads of the table [bytes] are rooted in. A read the checks
 * would still let beyond the buffer is refused as malformed too.
 */
private fun <T> _fromBytes(bytes: kotlin.ByteArray, read: (_Table) -> T): T =
    try {
        read(_Buffer(bytes).root())
    } catch (error: java.lang.IndexOutOfBoundsException) {
        throw kotlin.IllegalArgumentException("malformed FlatBuffer: a read reaches beyond the buffer", error)
    } catch (error: java.nio.BufferUnderflowException) {
        throw kotlin.IllegalArgumentException("malformed FlatBuffer: a read reaches beyond the buffer", error)
    }

/**
 * A buffer the layer reads, and what reading it has taken: every offset,
 * length and string checked before it is read.
 */
private class _Buffer(val array: kotlin.ByteArray) {
    val bytes: java.nio.ByteBuffer = java.nio.ByteBuffer.wrap(array).order(java.nio.ByteOrder.LITTLE_ENDIAN)
    private val mostTables: kotlin.Int = kotlin.math.max(_mostTables, array.size / _smallestTable)
    private var tables: kotlin.Int = 0
    private var apparent: kotlin.Long = 0L

    /** The table the buffer is rooted in. */
    fun root(): _Table = table(follow(0), 0)

    /** [count] bytes more read: at most [_mostApparentSize] in all. */
    fun take(count: kotlin.Long) {
        apparent += count
        if (apparent > _mostApparentSize) throw _malformed("the buffer reads more bytes than the limit")
    }

    /** That the [length] bytes at [at] lie in the buffer. */
    fun check(at: kotlin.Long, length: kotlin.Long) {
        if (at < 0L || length < 0L || at + length > array.size) {
            throw _malformed("an offset or a length reaches beyond the buffer")
        }
    }

    fun u16(at: kotlin.Int): kotlin.Int {
        check(at.toLong(), 2L)
        return bytes.getShort(at).toInt() and 0xFFFF
    }

    fun u32(at: kotlin.Int): kotlin.Long {
        check(at.toLong(), 4L)
        return bytes.getInt(at).toLong() and 0xFFFFFFFFL
    }

    /** The position the unsigned offset at [at] points to. */
    fun follow(at: kotlin.Int): kotlin.Int {
        val target = at + u32(at)
        if (target >= array.size) throw _malformed("an offset reaches beyond the buffer")
        return target.toInt()
    }

    /** The table at [at], [depth] tables below the root. */
    fun table(at: kotlin.Int, depth: kotlin.Int): _Table {
        if (depth >= _mostDepth) throw _malformed("tables nest deeper than the limit")
        tables += 1
        if (tables > mostTables) throw _malformed("the buffer holds more tables than the limit")
        check(at.toLong(), 4L)
        val vtable = at.toLong() - bytes.getInt(at)
        if (vtable < 0L || vtable >= array.size) throw _malformed("a table's vtable lies outside the buffer")
        val vtableLength = u16(vtable.toInt())
        if (vtableLength % 2 != 0) throw _malformed("a vtable's lengths are no vtable's")
        // Shorter than its two lengths, a vtable holds no table size and no field: FlatBuffers-Swift
        // writes a table without fields so, the table its offset to the vtable alone.
        val tableLength = if (vtableLength < 4) 4 else u16(vtable.toInt() + 2)
        if (tableLength < 4) throw _malformed("a vtable's lengths are no vtable's")
        check(vtable, vtableLength.toLong())
        check(at.toLong(), tableLength.toLong())
        take(tableLength.toLong())
        return _Table(this, at, vtable.toInt(), vtableLength, tableLength, depth)
    }

    /** The string at [at]: ended by its terminator, UTF-8 – a byte that is not refused, never replaced. */
    fun string(at: kotlin.Int): kotlin.String {
        val length = u32(at)
        val start = at + 4
        check(start.toLong(), length + 1L)
        if (array[start + length.toInt()] != 0.toByte()) throw _malformed("a string ends without its terminator")
        take(length)
        return try {
            java.nio.charset.StandardCharsets.UTF_8.newDecoder()
                .decode(java.nio.ByteBuffer.wrap(array, start, length.toInt()))
                .toString()
        } catch (error: java.nio.charset.CharacterCodingException) {
            throw _malformed("a string is not UTF-8")
        }
    }
}

/**
 * A table of the buffer: each field checked as it is read, a scalar the
 * table lacks its type's zero.
 */
private class _Table(
    val buffer: _Buffer,
    val at: kotlin.Int,
    val vtable: kotlin.Int,
    val vtableLength: kotlin.Int,
    val tableLength: kotlin.Int,
    val depth: kotlin.Int,
) {
    /** Where the field at [voffset] lies, its [size] bytes inside the table: `-1` where the table lacks it. */
    fun field(voffset: kotlin.Int, size: kotlin.Int): kotlin.Int {
        if (voffset + 2 > vtableLength) return -1
        val offset = buffer.u16(vtable + voffset)
        if (offset == 0) return -1
        if (offset < 4 || offset + size > tableLength) throw _malformed("a field reaches beyond its table")
        return at + offset
    }

    /** Where the struct of [size] bytes at [voffset] is, inside the table: `null` where the table lacks it. */
    fun structure(voffset: kotlin.Int, size: kotlin.Int): kotlin.Int? {
        val position = field(voffset, size)
        return if (position < 0) null else position
    }

    /** Where the string, the vector or the table at [voffset] is: `-1` where the table lacks it. */
    fun reference(voffset: kotlin.Int): kotlin.Int {
        val position = field(voffset, 4)
        return if (position < 0) -1 else buffer.follow(position)
    }

    fun bool(voffset: kotlin.Int): kotlin.Boolean {
        val position = field(voffset, 1)
        return position >= 0 && buffer.bytes.get(position) != 0.toByte()
    }

    fun u8(voffset: kotlin.Int): kotlin.UByte {
        val position = field(voffset, 1)
        return if (position < 0) 0u else buffer.bytes.get(position).toUByte()
    }

    fun i8(voffset: kotlin.Int): kotlin.Byte {
        val position = field(voffset, 1)
        return if (position < 0) 0 else buffer.bytes.get(position)
    }

    fun u16(voffset: kotlin.Int): kotlin.UShort {
        val position = field(voffset, 2)
        return if (position < 0) 0u else buffer.bytes.getShort(position).toUShort()
    }

    fun i16(voffset: kotlin.Int): kotlin.Short {
        val position = field(voffset, 2)
        return if (position < 0) 0 else buffer.bytes.getShort(position)
    }

    fun u32(voffset: kotlin.Int): kotlin.UInt {
        val position = field(voffset, 4)
        return if (position < 0) 0u else buffer.bytes.getInt(position).toUInt()
    }

    fun i32(voffset: kotlin.Int): kotlin.Int {
        val position = field(voffset, 4)
        return if (position < 0) 0 else buffer.bytes.getInt(position)
    }

    fun u64(voffset: kotlin.Int): kotlin.ULong {
        val position = field(voffset, 8)
        return if (position < 0) 0u else buffer.bytes.getLong(position).toULong()
    }

    fun i64(voffset: kotlin.Int): kotlin.Long {
        val position = field(voffset, 8)
        return if (position < 0) 0L else buffer.bytes.getLong(position)
    }

    fun f32(voffset: kotlin.Int): kotlin.Float {
        val position = field(voffset, 4)
        return if (position < 0) 0.0f else buffer.bytes.getFloat(position)
    }

    fun f64(voffset: kotlin.Int): kotlin.Double {
        val position = field(voffset, 8)
        return if (position < 0) 0.0 else buffer.bytes.getDouble(position)
    }

    /** The string at [voffset]: `null` where the table lacks it. */
    fun string(voffset: kotlin.Int): kotlin.String? {
        val position = reference(voffset)
        return if (position < 0) null else buffer.string(position)
    }

    /** The `[ubyte]` at [voffset], copied out: `null` where the table lacks it. */
    fun bytes(voffset: kotlin.Int): kotlin.ByteArray? = vector(voffset)?.bytes()

    /** The table at [voffset]: `null` where the table lacks it. */
    fun table(voffset: kotlin.Int): _Table? {
        val position = reference(voffset)
        return if (position < 0) null else buffer.table(position, depth + 1)
    }

    /** The union at [voffset], its member's tag at [typeVoffset]: `null` where it holds none (the tag 0). */
    fun union(typeVoffset: kotlin.Int, voffset: kotlin.Int): _Union? {
        val tag = u8(typeVoffset).toInt()
        if (tag == 0) return null
        val member = table(voffset) ?: throw _malformed("a union names a member but holds no table")
        return _Union(tag, member)
    }

    /** The vector at [voffset]: `null` where the table lacks it. */
    fun vector(voffset: kotlin.Int): _Vector? {
        val position = reference(voffset)
        return if (position < 0) null else _Vector(buffer, position + 4, buffer.u32(position), depth)
    }
}

/** A union's member: its tag, from 1 in the schema's order, and its table. */
private class _Union(val tag: kotlin.Int, val table: _Table)

/** A vector of the buffer: its elements checked as they are read. */
private class _Vector(
    val buffer: _Buffer,
    val start: kotlin.Int,
    val length: kotlin.Long,
    val depth: kotlin.Int,
) {
    /** How many elements of [size] bytes each the vector holds, once they lie in the buffer. */
    fun elements(size: kotlin.Int): kotlin.Int {
        val bytes = length * size
        buffer.check(start.toLong(), bytes)
        buffer.take(bytes)
        return length.toInt()
    }

    /** The vector's bytes, a `[ubyte]`, copied out. */
    fun bytes(): kotlin.ByteArray {
        val count = elements(1)
        return buffer.array.copyOfRange(start, start + count)
    }

    /** Each scalar or struct of [size] bytes, as [read] reads it at its position. */
    fun <T> scalars(size: kotlin.Int, read: (java.nio.ByteBuffer, kotlin.Int) -> T): kotlin.collections.List<T> {
        val count = elements(size)
        return kotlin.collections.List(count) { index -> read(buffer.bytes, start + index * size) }
    }

    /** Each string, as [read] takes it. */
    fun <T> strings(read: (kotlin.String) -> T): kotlin.collections.List<T> {
        val positions = references()
        return kotlin.collections.List(positions.size) { index -> read(buffer.string(positions[index])) }
    }

    /** Each table, as [read] reads it. */
    fun <T> tables(read: (_Table) -> T): kotlin.collections.List<T> {
        val positions = references()
        return kotlin.collections.List(positions.size) { index -> read(buffer.table(positions[index], depth + 1)) }
    }

    /** Where the vector's offsets point to. */
    fun references(): kotlin.IntArray {
        val count = elements(4)
        return kotlin.IntArray(count) { index -> buffer.follow(start + index * 4) }
    }
}

/** [value], which the Rust writer always writes: a buffer without it is malformed. */
private fun <T : kotlin.Any> _present(value: T?, at: kotlin.String): T =
    value ?: throw kotlin.IllegalArgumentException("$at is missing")

/**
 * A member of the union [of] this build's readers do not know – bytes of a
 * newer build: reading it fails, as the Rust reader refuses it.
 */
private fun _unknownMember(of: kotlin.String, tag: kotlin.Int): kotlin.IllegalArgumentException =
    kotlin.IllegalArgumentException("$of holds a member this build does not know: $tag")

/**
 * A value of the enum [of] this build's readers do not know – bytes of a
 * newer build: reading it fails, as the Rust reader refuses it.
 */
private fun _unknownValue(of: kotlin.String, value: kotlin.Int): kotlin.IllegalArgumentException =
    kotlin.IllegalArgumentException("$of holds a value this build does not know: $value")

/** [items] as a set, in their order. */
private fun <T> _setOf(items: kotlin.collections.List<T>): kotlin.collections.Set<T> {
    val set = kotlin.collections.LinkedHashSet<T>(items.size)
    for (item in items) set.add(item)
    return set
}

/** [entries], each its key and its value, as a map in their order. */
private fun <K, V> _mapOf(entries: kotlin.collections.List<kotlin.Pair<K, V>>): kotlin.collections.Map<K, V> {
    val map = kotlin.collections.LinkedHashMap<K, V>(entries.size)
    for ((key, value) in entries) map[key] = value
    return map
}
"#;

pub(super) struct Layer<'a> {
    schema: &'a Schema,
    reading: Reading<'a>,
    /// The tuples' tables: a class of their own, though helper tables.
    tuples: BTreeSet<&'a str>,
    /// Each newtype's representation type.
    newtypes: BTreeMap<String, String>,
    problems: Vec<String>,
    refused: Vec<Refusal>,
}

impl<'a> Layer<'a> {
    fn new(schema: &'a Schema) -> Self {
        let mut tuples = BTreeSet::new();
        for crossing in &schema.types {
            if let Shape::Table(fields) = &crossing.shape {
                for field in fields {
                    tuples_of(&field.mapped, &mut tuples);
                }
            }
        }
        Self {
            schema,
            reading: Reading::of(schema),
            tuples,
            newtypes: BTreeMap::new(),
            problems: Vec::new(),
            refused: Vec::new(),
        }
    }

    fn has_class(&self, table: &str) -> bool {
        !self.reading.folded.contains(table) || self.tuples.contains(table)
    }

    fn check_package(&mut self, package: &str) {
        let named = !package.is_empty()
            && package
                .split('.')
                .all(|segment| is_identifier(segment) && !HARD_KEYWORDS.contains(&segment));
        if !named {
            self.problems.push(format!(
                "`{package}` is no Kotlin package to write the typed layer into"
            ));
        }
    }

    /// The name of a type the layer declares, which begins with the name of
    /// `beginning`. (None is named as a package the layer names – `kotlin`,
    /// `java`, `com`: the schema has no type in lower case.)
    fn check_type_name(&mut self, name: &str, beginning: Subject) {
        if name.starts_with('_') {
            self.refused.push(Refusal::taken(
                beginning,
                Language::Kotlin,
                "the Kotlin typed layer's own names begin with `_`",
            ));
        }
    }

    fn enumeration(
        &mut self,
        crossing: &CrossingType,
        repr: Scalar,
        variants: &[String],
    ) -> String {
        let name = kotlin_type(&crossing.name);
        // The entries are the layer's own, read by their value: flatc's
        // names for them are never called.
        let entries = variants;
        for entry in entries {
            if HARD_KEYWORDS.contains(&entry.as_str()) {
                self.refused.push(Refusal::reserved(
                    Subject::variant(self.schema, crossing, entry),
                    Language::Kotlin,
                    "a Kotlin enum has no entry of the name",
                ));
            }
        }
        let mut out = format!(
            "\n/** {} */\nenum class {name}(\n    \
             /** The value the schema gives it. */\n    \
             val value: {},\n\
             ) {{\n",
            origin_doc(&crossing.origin),
            scalar_type(repr)
        );
        for (index, entry) in entries.iter().enumerate() {
            let end = if index + 1 == entries.len() { ";" } else { "," };
            let _ = writeln!(out, "    {entry}({index}u){end}");
        }
        if let Some(withheld) = self.schema.withheld_as(crossing) {
            let _ = write!(out, "\n{}", prints_its_name(&withheld));
        }
        let _ = write!(
            out,
            "}}\n\nprivate fun {}(value: kotlin.Int): {name} =\n    when (value) {{\n",
            reader(&crossing.name)
        );
        for (index, entry) in entries.iter().enumerate() {
            let _ = writeln!(out, "        {index} -> {name}.{entry}");
        }
        let _ = write!(
            out,
            "        else -> throw _unknownValue(\"{}\", value)\n    }}\n",
            kotlin_string(&crossing.name)
        );
        out
    }

    fn union(&mut self, crossing: &CrossingType) -> String {
        let Shape::Union(members) = &crossing.shape else {
            return String::new();
        };
        let name = kotlin_type(&crossing.name);
        let label = kotlin_string(&crossing.name);
        let mut out = format!(
            "\n/** {} */\nsealed interface {name}\n\n\
             private fun {}(union: _Union?): {name}? {{\n    \
             if (union == null) return null\n    \
             return when (union.tag) {{\n",
            origin_doc(&crossing.origin),
            reader(&crossing.name)
        );
        for (index, member) in members.iter().enumerate() {
            let _ = writeln!(
                out,
                "        {} -> {}(union.table)",
                index + 1,
                reader(&member.table)
            );
        }
        let _ = write!(
            out,
            "        else -> throw _unknownMember(\"{label}\", union.tag)\n    }}\n}}\n"
        );
        out
    }

    fn table(&mut self, crossing: &CrossingType, fields: &[Field]) -> String {
        let name = kotlin_type(&crossing.name);
        let supertypes = match self.reading.member_of.get(crossing.name.as_str()) {
            Some(unions) => {
                let unions: Vec<String> = unions.iter().map(|union| kotlin_type(union)).collect();
                format!(" : {}", unions.join(", "))
            }
            None => String::new(),
        };
        let properties: Vec<String> = fields
            .iter()
            .map(|field| kotlin_field(&field.name))
            .collect();
        self.check_properties(
            properties
                .iter()
                .cloned()
                .zip(
                    fields
                        .iter()
                        .map(|field| Subject::field(crossing, &field.name)),
                )
                .collect(),
        );
        let from_bytes = format!(
            "/** The `{}` a buffer is rooted in. */\n\
             fun fromBytes(bytes: kotlin.ByteArray): {name} = _fromBytes(bytes, ::{})\n",
            crossing.name,
            reader(&crossing.name)
        );
        let doc = if self.tuples.contains(crossing.name.as_str()) {
            "A Rust tuple, its items `field0`, `field1`, ….".to_string()
        } else {
            origin_doc(&crossing.origin)
        };
        let printed = match self.schema.withheld_as(crossing) {
            Some(withheld) => format!("{}\n", prints_its_name(&withheld)),
            None => String::new(),
        };
        if fields.is_empty() {
            return format!(
                "\n/** {doc} */\ndata object {name}{supertypes} {{\n{printed}{}}}\n\n\
                 private fun {}(table: _Table): {name} = {name}\n",
                indent(&from_bytes, 4),
                reader(&crossing.name)
            );
        }
        let mut out = format!("\n/** {doc} */\ndata class {name}(\n");
        for (field, property) in fields.iter().zip(&properties) {
            let tipe = self.typed(&field.mapped);
            let default = if field.mapped.is_optional() {
                " = null"
            } else {
                ""
            };
            let _ = writeln!(out, "    val {property}: {tipe}{default},");
        }
        let _ = write!(
            out,
            "){supertypes} {{\n{printed}    companion object {{\n{}    }}\n}}\n\n\
             private fun {}(table: _Table): {name} =\n    \
             {name}(\n",
            indent(&from_bytes, 8),
            reader(&crossing.name)
        );
        for (field, property) in fields.iter().zip(&properties) {
            let at = format!("{}.{}", crossing.name, field.name);
            let mut vars = 0;
            let value = self.read(&field.mapped, field, "table", &at, &mut vars);
            let _ = writeln!(out, "        {property} = {value},");
        }
        out.push_str("    )\n");
        out
    }

    /// The names of a type's properties or of an object's functions: no two
    /// alike, none the layer's own.
    fn check_properties(&mut self, named: Vec<(String, Subject)>) {
        for (name, subject) in &named {
            if !is_takeable(name) {
                self.refused.push(Refusal::taken(
                    subject.clone(),
                    Language::Kotlin,
                    format!(
                        "its name in Kotlin, `{name}`, is the typed layer's own or only \
                         underscores"
                    ),
                ));
            }
        }
        self.refused.extend(alike(named, Language::Kotlin, |name| {
            format!("both are named `{name}`")
        }));
    }

    /// A struct: a data class, and its reader from the buffer's bytes at a
    /// position checked to hold the struct – each field at its offset.
    fn structure(&mut self, crossing: &CrossingType, layout: &StructLayout) -> String {
        let name = kotlin_type(&crossing.name);
        let properties: Vec<String> = layout
            .fields
            .iter()
            .map(|field| kotlin_field(&field.name))
            .collect();
        self.check_properties(
            properties
                .iter()
                .cloned()
                .zip(
                    layout
                        .fields
                        .iter()
                        .map(|field| Subject::field(crossing, &field.name)),
                )
                .collect(),
        );
        let mut out = format!(
            "\n/** {} */\ndata class {name}(\n",
            origin_doc(&crossing.origin)
        );
        for (field, property) in layout.fields.iter().zip(&properties) {
            let tipe = self.typed(&field.mapped);
            let _ = writeln!(out, "    val {property}: {tipe},");
        }
        let printed = match self.schema.withheld_as(crossing) {
            Some(withheld) => format!(" {{\n{}}}", prints_its_name(&withheld)),
            None => String::new(),
        };
        let _ = write!(
            out,
            "){printed}\n\nprivate fun {}(bytes: java.nio.ByteBuffer, at: kotlin.Int): {name} =\n    \
             {name}(\n",
            reader(&crossing.name)
        );
        for (field, property) in layout.fields.iter().zip(&properties) {
            let at = format!("{}.{}", crossing.name, field.name);
            let value = self.inline(&field.mapped, field.offset, field.element_size, &at);
            let _ = writeln!(out, "        {property} = {value},");
        }
        out.push_str("    )\n");
        out
    }

    /// The expression reading a struct's value of the mapping at the
    /// offset `offset` of the struct at `at` of `bytes`, one element `size`
    /// bytes.
    fn inline(&mut self, mapped: &Mapped, offset: usize, size: usize, at: &str) -> String {
        let position = if offset == 0 {
            "at".to_string()
        } else {
            format!("at + {offset}")
        };
        match mapped {
            Mapped::Scalar { scalar, .. } => scalar_at(*scalar, "bytes", &position),
            Mapped::Enum { ident, repr } => format!(
                "{}({}.toInt())",
                reader(&ident.to_string()),
                scalar_at(*repr, "bytes", &position)
            ),
            Mapped::Struct { ident } => {
                format!("{}(bytes, {position})", reader(&ident.to_string()))
            }
            Mapped::Newtype { ident, inner } => format!(
                "{}({})",
                kotlin_type(&ident.to_string()),
                self.inline(inner, offset, size, at)
            ),
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                let items: Vec<String> = (0..*len)
                    .map(|index| {
                        let position = format!("at + {}", offset + index);
                        let position = if offset + index == 0 {
                            "at".to_string()
                        } else {
                            position
                        };
                        format!("bytes.get({position})")
                    })
                    .collect();
                format!("kotlin.byteArrayOf({})", items.join(", "))
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                let items: Vec<String> = (0..*len)
                    .map(|index| self.inline(inner, offset + index * size, size, at))
                    .collect();
                format!("kotlin.collections.listOf({})", items.join(", "))
            }
            _ => self.unreadable(at, "a value of no fixed size in a struct"),
        }
    }

    /// The bytes the schema's struct `name` takes.
    fn struct_size(&mut self, name: &str) -> usize {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Struct(layout)) => layout.size,
            _ => {
                self.problems.push(format!(
                    "the schema holds no struct `{name}` the Kotlin typed layer reads"
                ));
                0
            }
        }
    }

    /// The Kotlin type a value of the mapping is – read and sent alike.
    fn typed(&mut self, mapped: &Mapped) -> String {
        match mapped {
            Mapped::Scalar { scalar, .. } => scalar_type(*scalar).to_string(),
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { phrase: ident, .. } => kotlin_type(&ident.to_string()),
            Mapped::Text(_) => "kotlin.String".to_string(),
            Mapped::Bytes(_) | Mapped::Uuid => "kotlin.ByteArray".to_string(),
            Mapped::Newtype { ident, inner } => {
                let representation = self.typed(inner);
                let name = ident.to_string();
                match self.newtypes.get(&name) {
                    Some(known) if known != &representation => self.problems.push(format!(
                        "the newtype `{name}` holds both `{known}` and `{representation}`"
                    )),
                    Some(_) => {}
                    None => {
                        self.newtypes.insert(name.clone(), representation);
                    }
                }
                kotlin_type(&name)
            }
            Mapped::Unit => "kotlin.Unit".to_string(),
            Mapped::Option { inner, .. } => format!("{}?", self.typed(inner)),
            Mapped::Seq { seq, inner, .. } => {
                let element = self.typed(inner);
                match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("kotlin.collections.Set<{element}>"),
                    _ => format!("kotlin.collections.List<{element}>"),
                }
            }
            Mapped::Map { key, value, .. } => format!(
                "kotlin.collections.Map<{}, {}>",
                self.typed(key),
                self.typed(value)
            ),
            Mapped::Tuple { name, .. } => kotlin_type(name),
            Mapped::Indirect { inner, .. } => self.typed(inner),
            Mapped::Absent => "kotlin.Nothing".to_string(),
        }
    }

    /// The expression reading `field` of the layer's `_Table` `table` as a
    /// value of the mapping: of the type [`Layer::typed`] names, a
    /// reference the buffer lacks thrown as malformed – but under an
    /// `Option`, where it is `null`.
    fn read(
        &mut self,
        mapped: &Mapped,
        field: &Field,
        table: &str,
        at: &str,
        vars: &mut usize,
    ) -> String {
        self.read_as(mapped, field, table, at, vars, false)
    }

    fn read_as(
        &mut self,
        mapped: &Mapped,
        field: &Field,
        table: &str,
        at: &str,
        vars: &mut usize,
        optional: bool,
    ) -> String {
        let voffset = field.voffset();
        let quoted = kotlin_string(at);
        let present = |value: String| {
            if optional {
                value
            } else {
                format!("_present({value}, \"{quoted}\")")
            }
        };
        match mapped {
            Mapped::Scalar { scalar, .. } => {
                format!("{table}.{}({voffset})", scalar_reader(*scalar))
            }
            Mapped::Enum { ident, repr } => format!(
                "{}({table}.{}({voffset}).toInt())",
                reader(&ident.to_string()),
                scalar_reader(*repr)
            ),
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => present(format!(
                "{}({table}.union({}, {voffset}))",
                reader(&ident.to_string()),
                field.type_voffset()
            )),
            Mapped::Option {
                inner,
                wrapper: Some(wrapper),
            } => {
                let Some(value) = self.helper_field(wrapper, "value") else {
                    return "kotlin.TODO()".to_string();
                };
                let wrapped = next_var("_w", vars);
                let read = self.read(inner, value, &wrapped, at, vars);
                format!("{table}.table({voffset})?.let {{ {wrapped} -> {read} }}")
            }
            Mapped::Option {
                inner,
                wrapper: None,
            } => self.read_as(inner, field, table, at, vars, true),
            Mapped::Newtype { ident, inner } => {
                let value = self.read_as(inner, field, table, at, vars, optional);
                let name = kotlin_type(&ident.to_string());
                if optional {
                    let var = next_var("_v", vars);
                    format!("{value}?.let {{ {var} -> {name}({var}) }}")
                } else {
                    format!("{name}({value})")
                }
            }
            Mapped::Indirect { inner, .. } => self.read_as(inner, field, table, at, vars, optional),
            Mapped::Text(_) => present(format!("{table}.string({voffset})")),
            Mapped::Bytes(_) | Mapped::Uuid => present(format!("{table}.bytes({voffset})")),
            Mapped::Table { ident } => {
                self.referred_table(&ident.to_string(), table, voffset, &quoted, vars, optional)
            }
            Mapped::Tuple { name, .. } => {
                self.referred_table(name, table, voffset, &quoted, vars, optional)
            }
            Mapped::Struct { ident } => {
                let name = ident.to_string();
                let size = self.struct_size(&name);
                let var = next_var("_v", vars);
                let found = format!("{table}.structure({voffset}, {size})");
                let read = format!("{}({table}.buffer.bytes, {var})", reader(&name));
                if optional {
                    format!("{found}?.let {{ {var} -> {read} }}")
                } else {
                    format!("_present({found}, \"{quoted}\").let {{ {var} -> {read} }}")
                }
            }
            Mapped::Unit if optional => format!("{table}.table({voffset})?.let {{ kotlin.Unit }}"),
            Mapped::Unit => {
                format!("_present({table}.table({voffset}), \"{quoted}\").let {{ kotlin.Unit }}")
            }
            Mapped::Seq { .. } | Mapped::Map { .. } => {
                let vector = next_var("_v", vars);
                let value = self.vector(mapped, &vector, at, vars);
                let found = format!("{table}.vector({voffset})");
                if optional {
                    format!("{found}?.let {{ {vector} -> {value} }}")
                } else {
                    format!("_present({found}, \"{quoted}\").let {{ {vector} -> {value} }}")
                }
            }
            Mapped::Absent => self.unreadable(at, "a type without values"),
        }
    }

    /// The expression reading the table `name` the field at `voffset` of
    /// `table` refers to, a table the buffer lacks thrown as malformed, but
    /// where `optional`.
    fn referred_table(
        &mut self,
        name: &str,
        table: &str,
        voffset: u16,
        quoted: &str,
        vars: &mut usize,
        optional: bool,
    ) -> String {
        if optional {
            let var = next_var("_v", vars);
            format!(
                "{table}.table({voffset})?.let {{ {var} -> {}({var}) }}",
                reader(name)
            )
        } else {
            format!(
                "{}(_present({table}.table({voffset}), \"{quoted}\"))",
                reader(name)
            )
        }
    }

    /// The expression reading the layer's `_Vector` `vector` – a list, a
    /// set, a map – as the layer's value.
    fn vector(&mut self, mapped: &Mapped, vector: &str, at: &str, vars: &mut usize) -> String {
        match mapped {
            Mapped::Seq { seq, inner, entry } => {
                let at = format!("{at}[]");
                let list = match entry {
                    Some(entry) => {
                        let Some(value) = self.helper_field(entry, "value") else {
                            return "kotlin.TODO()".to_string();
                        };
                        let element = next_var("_e", vars);
                        let read = self.read(inner, value, &element, &at, vars);
                        format!("{vector}.tables {{ {element} -> {read} }}")
                    }
                    None => self.elements(inner, vector, &at, vars),
                };
                match seq {
                    Seq::HashSet | Seq::BTreeSet => format!("_setOf({list})"),
                    _ => list,
                }
            }
            Mapped::Map {
                key, value, entry, ..
            } => {
                let (Some(key_field), Some(value_field)) = (
                    self.helper_field(entry, "key"),
                    self.helper_field(entry, "value"),
                ) else {
                    return "kotlin.TODO()".to_string();
                };
                let element = next_var("_e", vars);
                let key = self.read(key, key_field, &element, &format!("{at}.key"), vars);
                let value = self.read(value, value_field, &element, &format!("{at}.value"), vars);
                format!("_mapOf({vector}.tables {{ {element} -> kotlin.Pair({key}, {value}) }})")
            }
            _ => self.unreadable(at, "a value as a vector"),
        }
    }

    /// The expression reading every element of the vector `vector` that
    /// holds its elements itself – scalars, enums, strings, tables – as the
    /// layer's values.
    fn elements(&mut self, mapped: &Mapped, vector: &str, at: &str, vars: &mut usize) -> String {
        match innermost(mapped) {
            Mapped::Scalar { scalar, .. } | Mapped::Enum { repr: scalar, .. } => {
                let bytes = next_var("_b", vars);
                let position = next_var("_p", vars);
                let raw = scalar_at(*scalar, &bytes, &position);
                let value = self.element(mapped, raw, at);
                format!(
                    "{vector}.scalars({}) {{ {bytes}, {position} -> {value} }}",
                    scalar_size(*scalar)
                )
            }
            Mapped::Text(_) => {
                let string = next_var("_s", vars);
                let value = self.element(mapped, string.clone(), at);
                format!("{vector}.strings {{ {string} -> {value} }}")
            }
            Mapped::Table { .. } | Mapped::Tuple { .. } | Mapped::Unit => {
                let element = next_var("_t", vars);
                let value = self.element(mapped, element.clone(), at);
                format!("{vector}.tables {{ {element} -> {value} }}")
            }
            Mapped::Struct { ident } => {
                let size = self.struct_size(&ident.to_string());
                let bytes = next_var("_b", vars);
                let position = next_var("_p", vars);
                let value = self.element(mapped, format!("{bytes}, {position}"), at);
                format!("{vector}.scalars({size}) {{ {bytes}, {position} -> {value} }}")
            }
            _ => self.unreadable(at, "an element no vector holds"),
        }
    }

    /// The layer's value of a vector's element, from `raw`: the scalar read
    /// at its position, the string, the `_Table`.
    fn element(&mut self, mapped: &Mapped, raw: String, at: &str) -> String {
        match mapped {
            Mapped::Scalar { .. } | Mapped::Text(_) => raw,
            Mapped::Enum { ident, .. } => format!("{}({raw}.toInt())", reader(&ident.to_string())),
            Mapped::Table { ident } | Mapped::Struct { ident } => {
                format!("{}({raw})", reader(&ident.to_string()))
            }
            Mapped::Tuple { name, .. } => format!("{}({raw})", reader(name)),
            Mapped::Unit => "kotlin.Unit".to_string(),
            Mapped::Newtype { ident, inner } => {
                let inner = self.element(inner, raw, at);
                format!("{}({inner})", kotlin_type(&ident.to_string()))
            }
            Mapped::Indirect { inner, .. } => self.element(inner, raw, at),
            _ => self.unreadable(at, "an element no vector holds"),
        }
    }

    /// The field `name` of the helper table `table`, which a value is read
    /// through.
    fn helper_field(&mut self, table: &str, name: &str) -> Option<&'a Field> {
        let found = match self.schema.get(table).map(|crossing| &crossing.shape) {
            Some(Shape::Table(fields)) => fields.iter().find(|field| field.name == name),
            _ => None,
        };
        if found.is_none() {
            self.problems.push(format!(
                "the schema holds no field `{table}.{name}` the Kotlin typed layer reads"
            ));
        }
        found
    }

    /// A value the schema never holds where the layer found it – a problem,
    /// the mapping and the layer disagreeing.
    fn unreadable(&mut self, at: &str, what: &str) -> String {
        self.problems.push(format!(
            "`{at}`: the Kotlin typed layer cannot read {what} here"
        ));
        "kotlin.TODO()".to_string()
    }
}

/// The mapping a newtype and a pointer hold, seen through.
fn innermost(mapped: &Mapped) -> &Mapped {
    match mapped {
        Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => innermost(inner),
        _ => mapped,
    }
}

/// The layer's function reading the schema type `name` from its `_Table`
/// (an enum's from its value, a union's from its `_Union`).
fn reader(name: &str) -> String {
    format!("_read{}", kotlin_type(name))
}

/// The `_Table`'s function reading a scalar field: its type's zero where
/// the table lacks it.
fn scalar_reader(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "bool",
        Scalar::U8 => "u8",
        Scalar::I8 => "i8",
        Scalar::U16 => "u16",
        Scalar::I16 => "i16",
        Scalar::U32 => "u32",
        Scalar::I32 => "i32",
        Scalar::U64 => "u64",
        Scalar::I64 => "i64",
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
    }
}

/// The scalar at `position` of the `ByteBuffer` `bytes`, of the layer's
/// type: an unsigned one from the signed type of its width, its bits kept.
fn scalar_at(scalar: Scalar, bytes: &str, position: &str) -> String {
    match scalar {
        Scalar::Bool => format!("{bytes}.get({position}) != 0.toByte()"),
        Scalar::U8 => format!("{bytes}.get({position}).toUByte()"),
        Scalar::I8 => format!("{bytes}.get({position})"),
        Scalar::U16 => format!("{bytes}.getShort({position}).toUShort()"),
        Scalar::I16 => format!("{bytes}.getShort({position})"),
        Scalar::U32 => format!("{bytes}.getInt({position}).toUInt()"),
        Scalar::I32 => format!("{bytes}.getInt({position})"),
        Scalar::U64 => format!("{bytes}.getLong({position}).toULong()"),
        Scalar::I64 => format!("{bytes}.getLong({position})"),
        Scalar::F32 => format!("{bytes}.getFloat({position})"),
        Scalar::F64 => format!("{bytes}.getDouble({position})"),
    }
}

/// The bytes a scalar takes in a vector.
fn scalar_size(scalar: Scalar) -> u8 {
    match scalar {
        Scalar::Bool | Scalar::U8 | Scalar::I8 => 1,
        Scalar::U16 | Scalar::I16 => 2,
        Scalar::U32 | Scalar::I32 | Scalar::F32 => 4,
        Scalar::U64 | Scalar::I64 | Scalar::F64 => 8,
    }
}

/// The Kotlin type of a scalar: unsigned for an unsigned one.
fn scalar_type(scalar: Scalar) -> &'static str {
    match scalar {
        Scalar::Bool => "kotlin.Boolean",
        Scalar::U8 => "kotlin.UByte",
        Scalar::I8 => "kotlin.Byte",
        Scalar::U16 => "kotlin.UShort",
        Scalar::I16 => "kotlin.Short",
        Scalar::U32 => "kotlin.UInt",
        Scalar::I32 => "kotlin.Int",
        Scalar::U64 => "kotlin.ULong",
        Scalar::I64 => "kotlin.Long",
        Scalar::F32 => "kotlin.Float",
        Scalar::F64 => "kotlin.Double",
    }
}

/// Whether a field or a function may take the Kotlin name `name`: not
/// one of the layer's own (`_` and a lower-case letter: `_b`, `_present`,
/// `_readShelf`) and not only underscores, which Kotlin reserves.
pub(super) fn is_takeable(name: &str) -> bool {
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some('_'), Some(second)) if second.is_ascii_lowercase() => false,
        _ => !name.chars().all(|c| c == '_'),
    }
}

/// The tuples' tables a value of the mapping holds.
fn tuples_of<'m>(mapped: &'m Mapped, tuples: &mut BTreeSet<&'m str>) {
    match mapped {
        Mapped::Tuple { name, items } => {
            tuples.insert(name);
            for item in items {
                tuples_of(item, tuples);
            }
        }
        Mapped::Option { inner, .. }
        | Mapped::Seq { inner, .. }
        | Mapped::Newtype { inner, .. }
        | Mapped::Indirect { inner, .. } => tuples_of(inner, tuples),
        Mapped::Map { key, value, .. } => {
            tuples_of(key, tuples);
            tuples_of(value, tuples);
        }
        Mapped::Scalar { .. }
        | Mapped::Enum { .. }
        | Mapped::Text(_)
        | Mapped::Bytes(_)
        | Mapped::Uuid
        | Mapped::Table { .. }
        | Mapped::Struct { .. }
        | Mapped::Union { .. }
        | Mapped::Worded { .. }
        | Mapped::Unit
        | Mapped::Absent => {}
    }
}

/// Whether `name` is a plain Kotlin identifier.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Text inside a Kotlin string literal: `\`, `"` and `$` escaped.
fn kotlin_string(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
}

/// Each line of `text` indented by `by`.
fn indent(text: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    text.lines().map(|line| format!("{pad}{line}\n")).collect()
}

/// Where the app's codegen step writes for a Kotlin shell: the schema's
/// `.fbs` – what the bytes are, for the shells whose code flatc writes;
/// the Kotlin shell needs no flatc –, and the typed layer in the package
/// `package`, `<kotlin>/<package's folders>/<stem>.kt`.
#[derive(Debug, Clone, Copy)]
pub struct KotlinFiles<'p> {
    pub fbs: &'p Path,
    /// The source folder the packages' folders are in.
    pub kotlin: &'p Path,
    pub package: &'p str,
}

/// Writes the schema's `.fbs` and its Kotlin typed layer, each unless it
/// holds that content already – an unchanged schema leaves the build
/// tools' timestamps alone. Returns the typed layer's path: the one
/// Kotlin file the shell compiles, against `flatbuffers-java`.
///
/// # Errors
/// What [`emit_kotlin`] refuses, a `.fbs` path without a file name, a file
/// that cannot be written.
pub fn write_kotlin(schema: &Schema, files: &KotlinFiles) -> Result<PathBuf, WriteError> {
    let stem = stem(files.fbs)?;
    let layer = emit_kotlin(schema, files.package).map_err(WriteError::Schema)?;
    let folder: PathBuf = files.package.split('.').collect();
    let typed = files.kotlin.join(folder).join(format!("{stem}.kt"));
    write(files.fbs, &emit_fbs(&schema.types))?;
    write(&typed, &layer)?;
    Ok(typed)
}
