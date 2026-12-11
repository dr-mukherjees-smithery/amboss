//! FlatBuffers both ways: what the generated code writes a crossing type
//! with ([`WriteFlat`]; one a view holds that is worded, with the app's
//! phrasing: [`WriteWorded`]), reads a shell's bytes back with
//! ([`ReadFlat`]), and the checked reader under it ([`FlatBuffer`]).
//!
//! The generated `api` module implements both traits for the types that
//! cross, keyed by its own `FieldKey`: a sub-crate's type is foreign to the
//! app, the key is the app's, so the impl is the app's (the orphan rule
//! takes a local type among the trait's parameters). Which bytes a type
//! writes is the schema's (`amboss_schema`), the same for every shell.
//!
//! The reader takes bytes from a shell and trusts none of them: every
//! offset, length and string is checked before it is read, tables nest at
//! most [`MOST_DEPTH`] deep, a buffer holds at most [`MOST_TABLES`] tables
//! or one per [`SMALLEST_TABLE`] bytes of it, whichever is more, and reads
//! at most [`MOST_APPARENT_SIZE`] bytes in all – the limits of
//! `flatbuffers`' own verifier, the table count grown with the buffer. A
//! buffer that breaks one is
//! [`FlatError::Malformed`]; nothing panics, nothing is `unsafe`.
//!
//! A struct of fixed-size fields is written inline, as its bytes
//! ([`InlineStruct`]: [`push_struct`] into a table's slot,
//! [`struct_vector`] a vector of them as one block, `put_struct` into
//! another struct), and read from them ([`FlatStruct`]) – bounds checked,
//! a vector's block once; reading one counts no table.

use std::any::{Any, TypeId};
use std::cell::Cell;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

pub use flatbuffers;
use flatbuffers::{
    FlatBufferBuilder, Push, PushAlignment, TableFinishedWIPOffset, UnionWIPOffset, WIPOffset,
};

mod lent;
pub use lent::{MOST_KEPT, write_lent};

/// A table as its writer returns it.
pub type TableOffset = WIPOffset<TableFinishedWIPOffset>;

/// A union's value as its writer returns it: the variant's tag (from 1, in
/// the order the schema declares the variants) and its table.
#[derive(Clone, Copy)]
pub struct UnionOffset {
    pub tag: u8,
    pub value: WIPOffset<UnionWIPOffset>,
}

impl UnionOffset {
    /// The union of the variant `tag` held by `table`.
    pub fn new(tag: u8, table: TableOffset) -> Self {
        Self {
            tag,
            value: table.as_union_value(),
        }
    }
}

/// A struct of fixed-size fields as it is written: its `N` bytes,
/// little-endian, its padding zero, `A` the alignment of its largest field
/// (1, 2, 4 or 8) – flatc's layout, which the schema computes. Written into
/// a table's slot by [`push_struct`], into a vector by [`struct_vector`],
/// into another struct at its offset by [`InlineStruct::put_struct`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineStruct<const N: usize, const A: usize>([u8; N]);

impl<const N: usize, const A: usize> InlineStruct<N, A> {
    /// The struct with every byte zero – what each field is put into.
    pub fn zeroed() -> Self {
        Self([0; N])
    }

    /// Puts the scalar at the offset `at` – a field's, from the struct's
    /// layout, so it lies within the `N` bytes.
    pub fn put<T: FlatScalar>(&mut self, at: usize, value: T) {
        if let Some(slot) = at
            .checked_add(T::SIZE)
            .and_then(|end| self.0.get_mut(at..end))
        {
            value.write_le(slot);
        }
    }

    /// Puts the struct at the offset `at` – a field's, from the layout.
    pub fn put_struct<const M: usize, const B: usize>(
        &mut self,
        at: usize,
        value: InlineStruct<M, B>,
    ) {
        if let Some(slot) = at.checked_add(M).and_then(|end| self.0.get_mut(at..end)) {
            slot.copy_from_slice(&value.0);
        }
    }

    /// The struct's bytes.
    pub fn bytes(&self) -> &[u8; N] {
        &self.0
    }
}

/// A vector of structs as its writer returns it.
pub type StructsOffset = WIPOffset<StructsWIPOffset>;

/// The type of a [`StructsOffset`]: a vector whose elements are structs
/// written inline.
#[derive(Debug, Clone, Copy)]
pub struct StructsWIPOffset;

/// Writes the struct inline into the table being built, at the field of
/// `voffset`: aligned to `A` and its `N` bytes, as flatc's builders write
/// a struct – pushed as words of `A` bytes, the last first, the first
/// tracked as the field.
pub fn push_struct<const N: usize, const A: usize>(
    fbb: &mut FlatBufferBuilder<'_>,
    voffset: u16,
    value: InlineStruct<N, A>,
) {
    match A {
        8 => push_slot_words::<u64>(fbb, voffset, &value.0),
        4 => push_slot_words::<u32>(fbb, voffset, &value.0),
        2 => push_slot_words::<u16>(fbb, voffset, &value.0),
        _ => push_slot_words::<u8>(fbb, voffset, &value.0),
    }
}

/// A vector of the structs, one block: its length and the block aligned
/// as flatc's builders align them (to `A`, at least 4), the structs one
/// after the other – the block's room made once and each struct's bytes
/// copied into it.
pub fn struct_vector<const N: usize, const A: usize>(
    fbb: &mut FlatBufferBuilder<'_>,
    items: &[InlineStruct<N, A>],
) -> StructsOffset {
    WIPOffset::new(fbb.create_vector(items).value())
}

/// A struct as the builder writes a vector's element: its `N` bytes,
/// aligned to `A` – flatc's builders' `Push` of a struct.
impl<const N: usize, const A: usize> Push for InlineStruct<N, A> {
    type Output = InlineStruct<N, A>;

    // The trait's method is `unsafe` for its callers: they hand a `dst` of
    // at least `size()` bytes. This one does nothing unsafe – the bytes are
    // copied into the part of `dst` that is there.
    unsafe fn push(&self, dst: &mut [u8], _written_len: usize) {
        if let Some(slot) = dst.get_mut(..N) {
            slot.copy_from_slice(&self.0);
        }
    }

    fn size() -> usize {
        N
    }

    fn alignment() -> PushAlignment {
        PushAlignment::new(A)
    }
}

/// Pushes the words of `bytes` but the first, the last first – each push
/// aligned to the word, so the first aligns the struct's end and the rest
/// add no padding –, and returns the first.
fn push_words<W: FlatScalar + Push>(fbb: &mut FlatBufferBuilder<'_>, bytes: &[u8]) -> Option<W> {
    let mut words = (0..bytes.len() / W::SIZE).filter_map(|index| {
        let at = index * W::SIZE;
        bytes.get(at..at + W::SIZE).and_then(W::from_le)
    });
    let first = words.next();
    for word in words.rev() {
        fbb.push(word);
    }
    first
}

fn push_slot_words<W: FlatScalar + Push>(
    fbb: &mut FlatBufferBuilder<'_>,
    voffset: u16,
    bytes: &[u8],
) {
    if let Some(first) = push_words::<W>(fbb, bytes) {
        fbb.push_slot_always(voffset, first);
    }
}

/// Every element `items` reads, into a vector made once for their number
/// – a vector of structs, read from its block; the first element refused
/// ends the read.
pub fn read_all<T>(
    items: impl ExactSizeIterator<Item = Result<T, FlatError>>,
) -> Result<Vec<T>, FlatError> {
    let mut all = Vec::with_capacity(items.len());
    for item in items {
        all.push(item?);
    }
    Ok(all)
}

/// A crossing type written into a FlatBuffer: a struct as its table
/// ([`TableOffset`]) or, all of its fields fixed-size, as its bytes
/// ([`InlineStruct`]), an enum with data as its union ([`UnionOffset`]), a
/// fieldless enum as its value (`u8`; `u16` over 256 variants). `K` is the
/// generated `api` module's key.
pub trait WriteFlat<K> {
    /// What the type writes.
    type Written: Copy;
    /// Writes the value – the tables, strings and vectors it holds before
    /// its own, as a FlatBuffer is built – and returns what refers to it.
    fn write_flat(&self, fbb: &mut FlatBufferBuilder<'_>) -> Self::Written;
}

/// A crossing type a view holds that is worded (`#[amboss::worded]`) or
/// holds a worded value, written with the app's phrasing `P` (the
/// generated `Phrasing`, which the bridge hands with the capabilities): a
/// worded value as its phrase – the union `TextPhrase` of the app's
/// schema –, every other field as [`WriteFlat`] writes it. Only a view's
/// writer has the phrasing, so no other root holds such a type – the
/// schema refuses one elsewhere. `K` is the generated `api` module's key.
pub trait WriteWorded<K, P: ?Sized> {
    /// What the type writes.
    type Written: Copy;
    /// Writes the value with `phrasing`, as [`WriteFlat::write_flat`]
    /// writes one.
    fn write_worded(&self, fbb: &mut FlatBufferBuilder<'_>, phrasing: &P) -> Self::Written;
}

/// A crossing type read back from a shell's bytes, owned: a struct from its
/// table ([`FlatTable`]) or, all of its fields fixed-size, from its bytes
/// ([`FlatStruct`]), an enum with data from its union ([`FlatUnion`]), a
/// fieldless enum from its value. `K` is the generated `api` module's key.
pub trait ReadFlat<K>: Sized {
    /// Where the value is read from.
    type From<'a>;
    fn read_flat(from: Self::From<'_>) -> Result<Self, FlatError>;
}

/// What a shell's bytes cannot give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlatError {
    /// The bytes are no buffer of the schema: an offset or a length beyond
    /// the buffer, a string not UTF-8, a field missing, a variant unknown,
    /// a limit passed.
    Malformed(String),
    /// A value its type's validating constructor refused: the field
    /// (`ShelfModel::add_book.title`), the constructor's reason – its
    /// error's text – and the error itself (`refusal`).
    Refused {
        field: String,
        reason: String,
        refusal: ArgumentRefusal,
    },
}

impl fmt::Display for FlatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlatError::Malformed(reason) => write!(f, "malformed FlatBuffer: {reason}"),
            FlatError::Refused { field, reason, .. } => write!(f, "`{field}` refused: {reason}"),
        }
    }
}

impl std::error::Error for FlatError {}

impl FlatError {
    /// A field the schema requires that is absent.
    pub fn missing(field: &str) -> Self {
        FlatError::Malformed(format!("`{field}` is missing"))
    }

    /// A tag or a value naming no variant of `owner`.
    pub fn unknown_variant(owner: &str, value: u16) -> Self {
        FlatError::Malformed(format!("`{owner}` has no variant {value}"))
    }

    /// The value of `field` its validating constructor refused with
    /// `error`: its text the reason, the error kept for the app's wording.
    pub fn refused<E: fmt::Display + Send + Sync + 'static>(field: &str, error: E) -> Self {
        FlatError::Refused {
            field: field.to_string(),
            reason: error.to_string(),
            refusal: ArgumentRefusal::new(error),
        }
    }

    /// A refusal named by where it sits: the parameter of a command
    /// (`ShelfModel::add_book.title`) before the type that refused
    /// (`ShelfModel::add_book.title (Title)`).
    pub fn at(self, place: &str) -> Self {
        match self {
            FlatError::Refused {
                field,
                reason,
                refusal,
            } => FlatError::Refused {
                field: format!("{place} ({field})"),
                reason,
                refusal,
            },
            malformed => malformed,
        }
    }
}

/// The error a type's validating function (`#[amboss::validated(by = …)]`)
/// refused a shell's value with, kept as it returned it – in
/// `FlatError::Refused` and the generated `ProcessingError::RefusedArgument`
/// –, so the app's wording reads it back by its type ([`Self::error`]) and
/// words the refusal as it words its commands' own: the type's function
/// validates, nothing validates again. Two are equal when their errors are
/// of one type – the text beside them (`reason`) tells the values apart.
#[derive(Clone)]
pub struct ArgumentRefusal {
    error: Arc<dyn Any + Send + Sync>,
    type_id: TypeId,
    type_name: &'static str,
}

impl ArgumentRefusal {
    /// The refusal of `error`.
    pub fn new<E: Send + Sync + 'static>(error: E) -> Self {
        Self {
            error: Arc::new(error),
            type_id: TypeId::of::<E>(),
            type_name: std::any::type_name::<E>(),
        }
    }

    /// The validating function's error, when it is an `E`.
    pub fn error<E: 'static>(&self) -> Option<&E> {
        self.error.downcast_ref::<E>()
    }

    /// The error's type, as Rust names it.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }
}

impl fmt::Debug for ArgumentRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ArgumentRefusal")
            .field(&self.type_name)
            .finish()
    }
}

impl PartialEq for ArgumentRefusal {
    fn eq(&self, other: &Self) -> bool {
        self.type_id == other.type_id
    }
}

impl Eq for ArgumentRefusal {}

/// What a type's validating function (`#[amboss::validated(by = …)]`)
/// returns: the value itself – a function that refuses nothing – or a
/// `Result` whose refusal names the type.
pub trait ShellBuilt<T> {
    fn shell_built(self, name: &str) -> Result<T, FlatError>;
}

impl<T> ShellBuilt<T> for T {
    fn shell_built(self, _name: &str) -> Result<T, FlatError> {
        Ok(self)
    }
}

impl<T, E: fmt::Display + Send + Sync + 'static> ShellBuilt<T> for Result<T, E> {
    fn shell_built(self, name: &str) -> Result<T, FlatError> {
        self.map_err(|error| FlatError::refused(name, error))
    }
}

/// A value read where it sits, a refusal named by the place
/// ([`FlatError::at`]): a command's parameter.
pub fn read_at<T>(
    place: &str,
    read: impl FnOnce() -> Result<T, FlatError>,
) -> Result<T, FlatError> {
    read().map_err(|error| error.at(place))
}

/// The arguments a shell pulls a view without parameters with: none – any
/// bytes are no arguments of it.
pub fn no_arguments(args: &[u8], view: &str) -> Result<(), FlatError> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(FlatError::Malformed(format!(
            "the view `{view}` takes no arguments, {} bytes came",
            args.len()
        )))
    }
}

/// A view a shell names at its open, as a pull names it: its kind
/// (`ViewKind`'s value) and the bytes of its arguments – none for a view
/// without parameters. The open message's views (`OpenViews { views }`) are
/// of it; the generated `api` module re-exports it, so the schema maps it
/// as a type of the app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenView {
    pub kind: u16,
    pub args: Vec<u8>,
}

/// A view the runtime pulled at the open, right after the app's state was
/// loaded, as a first pull – no digest held –: its kind, the digest of its
/// arguments' bytes (none for a view named without arguments), its bytes
/// and their digest, which the shell keeps and sends with its next pull.
/// The open's answer (`OpenAnswer`) holds them in the order named; the
/// generated `api` module re-exports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedView {
    pub kind: u16,
    pub args_digest: Option<[u8; 16]>,
    pub bytes: Vec<u8>,
    pub digest: [u8; 16],
}

/// Finishes the buffer at its root table and hands its bytes out.
pub fn finish(mut fbb: FlatBufferBuilder<'_>, root: TableOffset) -> Vec<u8> {
    fbb.finish_minimal(root);
    fbb.finished_data().to_vec()
}

/// A finished buffer as the builder wrote it: the builder's own buffer,
/// the bytes from `head` on – a builder writes from the back. A pull's
/// bytes are handed to the shell as they lie ([`finished`]), not copied
/// out as [`finish`] copies them.
#[derive(Debug)]
pub struct Finished {
    buffer: Vec<u8>,
    head: usize,
}

impl Finished {
    /// The bytes, as a shell reads them.
    pub fn as_slice(&self) -> &[u8] {
        self.buffer.get(self.head..).unwrap_or_default()
    }

    /// The bytes in a `Vec` of their own: moved to its front (no new
    /// buffer; the bytes are copied within it).
    pub fn into_vec(self) -> Vec<u8> {
        let Self { mut buffer, head } = self;
        buffer.drain(..head.min(buffer.len()));
        buffer
    }

    /// The builder's buffer and where the bytes begin in it.
    pub fn into_parts(self) -> (Vec<u8>, usize) {
        (self.buffer, self.head)
    }
}

/// Finishes the buffer at its root table and hands the builder's buffer
/// out as it is: no copy.
pub fn finished(mut fbb: FlatBufferBuilder<'_>, root: TableOffset) -> Finished {
    fbb.finish_minimal(root);
    let (buffer, head) = fbb.collapse();
    Finished { buffer, head }
}

/// An empty table: a unit variant's, `()`'s.
pub fn empty_table(fbb: &mut FlatBufferBuilder<'_>) -> TableOffset {
    let start = fbb.start_table();
    fbb.end_table(start)
}

/// A fixed array of bytes from a `[ubyte]`, its length checked.
pub fn byte_array<const N: usize>(bytes: &[u8], field: &str) -> Result<[u8; N], FlatError> {
    <[u8; N]>::try_from(bytes).map_err(|_| wrong_length(field, bytes.len(), N))
}

/// A fixed array from a vector's elements, its length checked.
pub fn array_of<T, const N: usize>(items: Vec<T>, field: &str) -> Result<[T; N], FlatError> {
    let len = items.len();
    <[T; N]>::try_from(items).map_err(|_| wrong_length(field, len, N))
}

fn wrong_length(field: &str, len: usize, expected: usize) -> FlatError {
    FlatError::Malformed(format!("`{field}` holds {len} values, not {expected}"))
}

/// A platform-wide integer (`usize`, `isize`) from its written `ulong` /
/// `long`, checked.
pub fn narrow<T: TryFrom<W>, W: Copy + fmt::Display>(
    value: W,
    field: &str,
) -> Result<T, FlatError> {
    T::try_from(value).map_err(|_| {
        FlatError::Malformed(format!(
            "`{field}` holds {value}, beyond this platform's width"
        ))
    })
}

/// A map's entries (a set's elements) in the order they are written, so
/// equal content writes equal bytes – for a key that has no order of its
/// own (`Ord` derived): each key written once, alone by `write` (a table
/// of one field), into a scratch buffer, its bytes appended to one buffer
/// of all the keys' bytes, the entries sorted by them.
pub fn sorted_by_written<'v, T: ?Sized, V>(
    entries: impl Iterator<Item = (&'v T, V)>,
    write: impl Fn(&T, &mut FlatBufferBuilder<'_>) -> TableOffset,
) -> Vec<(&'v T, V)> {
    let mut scratch = FlatBufferBuilder::new();
    let mut written = Vec::new();
    let mut keyed: Vec<(Range<usize>, (&'v T, V))> = entries
        .map(|(key, value)| {
            scratch.reset();
            let root = write(key, &mut scratch);
            scratch.finish_minimal(root);
            let start = written.len();
            written.extend_from_slice(scratch.finished_data());
            (start..written.len(), (key, value))
        })
        .collect();
    keyed.sort_by(|a, b| written.get(a.0.clone()).cmp(&written.get(b.0.clone())));
    keyed.into_iter().map(|(_, entry)| entry).collect()
}

/// How deep tables nest in a shell's buffer – `flatbuffers`' verifier's
/// default.
pub const MOST_DEPTH: u32 = 64;
/// How many tables a shell's buffer holds at least – the verifier's
/// default; a larger buffer holds one per [`SMALLEST_TABLE`] bytes
/// ([`FlatBuffer::most_tables`]).
pub const MOST_TABLES: u32 = 1_000_000;
/// The fewest bytes a table takes: its own `soffset` to its vtable, 4
/// bytes, which no other table shares (vtables are shared, so they add
/// nothing). A buffer of `len` bytes thus holds no more than `len / 4`
/// tables, and a cap of `len / 4` keeps reading linear in the buffer –
/// what the cap is for – while a legitimate buffer of many small tables
/// (each one also reached through a 4-byte offset, so at most `len / 8`
/// of them) is never refused.
pub const SMALLEST_TABLE: usize = 4;
/// How many bytes reading a shell's buffer takes in all – tables, strings
/// and vectors, each counted every time it is read, so a buffer pointing
/// many times at one string is bounded too; the verifier's default.
pub const MOST_APPARENT_SIZE: usize = 1 << 31;

/// A shell's bytes as a FlatBuffer, and what reading them has taken.
pub struct FlatBuffer<'b> {
    bytes: &'b [u8],
    most_tables: u32,
    tables: Cell<u32>,
    apparent: Cell<usize>,
}

impl<'b> FlatBuffer<'b> {
    pub fn new(bytes: &'b [u8]) -> Self {
        Self {
            bytes,
            most_tables: Self::most_tables(bytes.len()),
            tables: Cell::new(0),
            apparent: Cell::new(0),
        }
    }

    /// How many tables a buffer of `len` bytes may hold:
    /// [`MOST_TABLES`], or one per [`SMALLEST_TABLE`] bytes when that is
    /// more.
    pub fn most_tables(len: usize) -> u32 {
        u32::try_from(len / SMALLEST_TABLE)
            .unwrap_or(u32::MAX)
            .max(MOST_TABLES)
    }

    /// The root table.
    pub fn root(&self) -> Result<FlatTable<'_>, FlatError> {
        let at = self.follow(0)?;
        self.table_at(at, 0)
    }

    fn take(&self, bytes: usize) -> Result<(), FlatError> {
        let apparent = self.apparent.get().saturating_add(bytes);
        if apparent > MOST_APPARENT_SIZE {
            return Err(malformed("the buffer reads more bytes than the limit"));
        }
        self.apparent.set(apparent);
        Ok(())
    }

    fn slice(&self, at: usize, len: usize) -> Result<&'b [u8], FlatError> {
        at.checked_add(len)
            .and_then(|end| self.bytes.get(at..end))
            .ok_or_else(|| malformed("an offset or a length reaches beyond the buffer"))
    }

    fn array<const N: usize>(&self, at: usize) -> Result<[u8; N], FlatError> {
        let bytes = self.slice(at, N)?;
        <[u8; N]>::try_from(bytes).map_err(|_| malformed("a value reaches beyond the buffer"))
    }

    fn u16_at(&self, at: usize) -> Result<u16, FlatError> {
        self.array(at).map(u16::from_le_bytes)
    }

    fn u32_at(&self, at: usize) -> Result<usize, FlatError> {
        self.array(at)
            .map(u32::from_le_bytes)
            .and_then(|value| usize::try_from(value).map_err(|_| malformed("an offset overflows")))
    }

    /// The position the unsigned offset at `at` points to.
    fn follow(&self, at: usize) -> Result<usize, FlatError> {
        let offset = self.u32_at(at)?;
        at.checked_add(offset)
            .filter(|target| *target < self.bytes.len())
            .ok_or_else(|| malformed("an offset reaches beyond the buffer"))
    }

    fn table_at(&self, at: usize, depth: u32) -> Result<FlatTable<'_>, FlatError> {
        if depth >= MOST_DEPTH {
            return Err(malformed("tables nest deeper than the limit"));
        }
        let tables = self.tables.get().saturating_add(1);
        if tables > self.most_tables {
            return Err(malformed("the buffer holds more tables than the limit"));
        }
        self.tables.set(tables);
        let soffset = i64::from(i32::from_le_bytes(self.array(at)?));
        let vtable = i64::try_from(at)
            .ok()
            .and_then(|at| at.checked_sub(soffset))
            .and_then(|vtable| usize::try_from(vtable).ok())
            .ok_or_else(|| malformed("a table's vtable lies outside the buffer"))?;
        let vtable_len = usize::from(self.u16_at(vtable)?);
        if vtable_len % 2 != 0 {
            return Err(malformed("a vtable's lengths are no vtable's"));
        }
        // A vtable is even and lies in the buffer – all flatc's verifiers
        // ask. One shorter than its two lengths holds no table size and no
        // field: FlatBuffers-Swift writes a table without fields so (a
        // vtable of 2 bytes), every field absent, the table its offset to
        // the vtable alone.
        let table_len = if vtable_len < 4 {
            SMALLEST_TABLE
        } else {
            usize::from(self.u16_at(vtable + 2)?)
        };
        if table_len < SMALLEST_TABLE {
            return Err(malformed("a vtable's lengths are no vtable's"));
        }
        self.slice(vtable, vtable_len)?;
        self.slice(at, table_len)?;
        self.take(table_len)?;
        Ok(FlatTable {
            buffer: self,
            at,
            vtable,
            vtable_len,
            table_len,
            depth,
        })
    }

    fn string_at(&self, at: usize) -> Result<&'b str, FlatError> {
        let len = self.u32_at(at)?;
        let start = at + 4;
        let bytes = self.slice(start, len)?;
        if self.slice(start + len, 1)?.first() != Some(&0) {
            return Err(malformed("a string ends without its terminator"));
        }
        self.take(len)?;
        std::str::from_utf8(bytes).map_err(|_| malformed("a string is not UTF-8"))
    }
}

fn malformed(reason: &str) -> FlatError {
    FlatError::Malformed(reason.to_string())
}

/// A scalar of the schema, read and written little-endian.
pub trait FlatScalar: Sized + Copy {
    const SIZE: usize;
    fn from_le(bytes: &[u8]) -> Option<Self>;
    /// Writes the value into `into`, [`Self::SIZE`] bytes.
    fn write_le(self, into: &mut [u8]);
}

macro_rules! flat_scalar {
    ($($t:ty),*) => {$(
        impl FlatScalar for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            fn from_le(bytes: &[u8]) -> Option<Self> {
                bytes.try_into().ok().map(<$t>::from_le_bytes)
            }
            fn write_le(self, into: &mut [u8]) {
                for (slot, byte) in into.iter_mut().zip(self.to_le_bytes()) {
                    *slot = byte;
                }
            }
        }
    )*};
}
flat_scalar!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);

impl FlatScalar for bool {
    const SIZE: usize = 1;
    fn from_le(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [byte] => Some(*byte != 0),
            _ => None,
        }
    }
    fn write_le(self, into: &mut [u8]) {
        if let Some(slot) = into.first_mut() {
            *slot = u8::from(self);
        }
    }
}

/// A struct of fixed-size fields in a shell's buffer: its bytes, checked
/// to lie in the buffer; each field read at its offset.
#[derive(Clone, Copy)]
pub struct FlatStruct<'a> {
    bytes: &'a [u8],
}

impl<'a> FlatStruct<'a> {
    /// The struct over its bytes.
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// The scalar at the offset `at`.
    pub fn scalar<T: FlatScalar>(&self, at: usize) -> Result<T, FlatError> {
        at.checked_add(T::SIZE)
            .and_then(|end| self.bytes.get(at..end))
            .and_then(T::from_le)
            .ok_or_else(|| malformed("a struct's field reaches beyond the struct"))
    }

    /// The struct of `size` bytes at the offset `at`.
    pub fn structure(&self, at: usize, size: usize) -> Result<FlatStruct<'a>, FlatError> {
        at.checked_add(size)
            .and_then(|end| self.bytes.get(at..end))
            .map(FlatStruct::new)
            .ok_or_else(|| malformed("a struct's field reaches beyond the struct"))
    }
}

/// A table of a shell's buffer: each field checked as it is read.
#[derive(Clone, Copy)]
pub struct FlatTable<'a> {
    buffer: &'a FlatBuffer<'a>,
    at: usize,
    vtable: usize,
    vtable_len: usize,
    table_len: usize,
    depth: u32,
}

/// A union field's value: the variant's tag and its table.
#[derive(Clone, Copy)]
pub struct FlatUnion<'a> {
    pub tag: u8,
    pub table: FlatTable<'a>,
}

impl<'a> FlatTable<'a> {
    /// Where the field at `voffset` lies, `size` bytes of it inside the
    /// table; `None` when it is absent.
    fn field(&self, voffset: u16, size: usize) -> Result<Option<usize>, FlatError> {
        let voffset = usize::from(voffset);
        if voffset + 2 > self.vtable_len {
            return Ok(None);
        }
        let offset = usize::from(self.buffer.u16_at(self.vtable + voffset)?);
        if offset == 0 {
            return Ok(None);
        }
        if offset < 4 || offset + size > self.table_len {
            return Err(malformed("a field reaches beyond its table"));
        }
        Ok(Some(self.at + offset))
    }

    /// The position a reference field (a string, a vector, a table) points
    /// to.
    fn reference(&self, voffset: u16) -> Result<Option<usize>, FlatError> {
        match self.field(voffset, 4)? {
            Some(at) => self.buffer.follow(at).map(Some),
            None => Ok(None),
        }
    }

    /// A scalar field, `default` when absent.
    pub fn scalar<T: FlatScalar>(&self, voffset: u16, default: T) -> Result<T, FlatError> {
        let Some(at) = self.field(voffset, T::SIZE)? else {
            return Ok(default);
        };
        T::from_le(self.buffer.slice(at, T::SIZE)?)
            .ok_or_else(|| malformed("a scalar reaches beyond the buffer"))
    }

    /// A struct field of `size` bytes, inline in the table.
    pub fn structure(
        &self,
        voffset: u16,
        size: usize,
    ) -> Result<Option<FlatStruct<'a>>, FlatError> {
        let Some(at) = self.field(voffset, size)? else {
            return Ok(None);
        };
        self.buffer
            .slice(at, size)
            .map(|bytes| Some(FlatStruct::new(bytes)))
    }

    /// A string field.
    pub fn string(&self, voffset: u16) -> Result<Option<&'a str>, FlatError> {
        self.reference(voffset)?
            .map(|at| self.buffer.string_at(at))
            .transpose()
    }

    /// A `[ubyte]` field.
    pub fn bytes(&self, voffset: u16) -> Result<Option<&'a [u8]>, FlatError> {
        self.vector(voffset)?
            .map(|vector| vector.bytes())
            .transpose()
    }

    /// A table field.
    pub fn table(&self, voffset: u16) -> Result<Option<FlatTable<'a>>, FlatError> {
        self.reference(voffset)?
            .map(|at| self.buffer.table_at(at, self.depth + 1))
            .transpose()
    }

    /// A union field: its type tag at `type_voffset`, its table at
    /// `voffset`; `None` when absent (the tag 0).
    pub fn union(
        &self,
        type_voffset: u16,
        voffset: u16,
    ) -> Result<Option<FlatUnion<'a>>, FlatError> {
        let tag: u8 = self.scalar(type_voffset, 0)?;
        if tag == 0 {
            return Ok(None);
        }
        let table = self
            .table(voffset)?
            .ok_or_else(|| malformed("a union names a variant but holds no table"))?;
        Ok(Some(FlatUnion { tag, table }))
    }

    /// A vector field.
    pub fn vector(&self, voffset: u16) -> Result<Option<FlatVector<'a>>, FlatError> {
        let Some(at) = self.reference(voffset)? else {
            return Ok(None);
        };
        let len = self.buffer.u32_at(at)?;
        Ok(Some(FlatVector {
            buffer: self.buffer,
            start: at + 4,
            len,
            depth: self.depth,
        }))
    }
}

/// A vector of a shell's buffer: its elements, checked as they are read.
#[derive(Clone, Copy)]
pub struct FlatVector<'a> {
    buffer: &'a FlatBuffer<'a>,
    start: usize,
    len: usize,
    depth: u32,
}

impl<'a> FlatVector<'a> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The vector's bytes, a `[ubyte]`.
    pub fn bytes(&self) -> Result<&'a [u8], FlatError> {
        let bytes = self.buffer.slice(self.start, self.len)?;
        self.buffer.take(self.len)?;
        Ok(bytes)
    }

    /// The elements' bytes, `size` each, checked to lie in the buffer.
    fn elements(&self, size: usize) -> Result<&'a [u8], FlatError> {
        let len = self
            .len
            .checked_mul(size)
            .ok_or_else(|| malformed("a vector's length overflows"))?;
        let bytes = self.buffer.slice(self.start, len)?;
        self.buffer.take(len)?;
        Ok(bytes)
    }

    /// Every scalar of the vector.
    pub fn scalars<T: FlatScalar>(&self) -> Result<Vec<T>, FlatError> {
        let bytes = self.elements(T::SIZE)?;
        (0..self.len)
            .map(|index| {
                let at = index * T::SIZE;
                bytes
                    .get(at..at + T::SIZE)
                    .and_then(T::from_le)
                    .ok_or_else(|| malformed("a scalar is cut short"))
            })
            .collect()
    }

    /// Every struct of the vector, `size` bytes each: one block, checked
    /// once to lie in the buffer.
    pub fn structs(
        &self,
        size: usize,
    ) -> Result<impl ExactSizeIterator<Item = FlatStruct<'a>> + use<'a>, FlatError> {
        if size == 0 {
            return Err(malformed("a struct takes no bytes"));
        }
        Ok(self.elements(size)?.chunks_exact(size).map(FlatStruct::new))
    }

    /// The positions the vector's offsets point to.
    fn references(&self) -> Result<Vec<usize>, FlatError> {
        self.elements(4)?;
        (0..self.len)
            .map(|index| self.buffer.follow(self.start + index * 4))
            .collect()
    }

    /// Every string of the vector.
    pub fn strings(&self) -> Result<Vec<&'a str>, FlatError> {
        self.references()?
            .into_iter()
            .map(|at| self.buffer.string_at(at))
            .collect()
    }

    /// Every table of the vector.
    pub fn tables(&self) -> Result<Vec<FlatTable<'a>>, FlatError> {
        self.references()?
            .into_iter()
            .map(|at| self.buffer.table_at(at, self.depth + 1))
            .collect()
    }
}
