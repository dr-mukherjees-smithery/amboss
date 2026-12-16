// The Kotlin side of `tests/kotlin_layer.rs`, compiled beside the fixture's
// Kotlin typed layer: it reads the bytes the fixture's core wrote into the
// folder it is handed, checks each against what the core held, and writes
// what it sends into the same folder for the core to read. Damaged bytes
// must be refused with an IllegalArgumentException – or read, where the
// damage leaves a valid buffer –, never another throwable. The case of
// withheld values is read whole, sent back as it was read, and printed – in
// every way Kotlin prints a value – without a value. A failed check ends the
// program with an error.

package fixture.amboss

import java.io.File

private lateinit var folder: File

private fun read(name: String): ByteArray = File(folder, name).readBytes()

private fun write(name: String, bytes: ByteArray) = File(folder, name).writeBytes(bytes)

private fun expect(holds: Boolean, what: String) {
    if (!holds) throw AssertionError(what)
}

private fun bytesOf(vararg values: Int): ByteArray = ByteArray(values.size) { values[it].toByte() }

/** That [read] refuses its bytes with an IllegalArgumentException whose message holds [saying]. */
private fun refused(what: String, saying: String, read: () -> Any?) {
    try {
        read()
    } catch (error: IllegalArgumentException) {
        expect(error.message.orEmpty().contains(saying), "$what is refused for `${error.message}`, not for `$saying`")
        return
    }
    throw AssertionError("$what is read")
}

/** That [read] reads its bytes or refuses them with an IllegalArgumentException, and throws nothing else. */
private fun readOrRefused(what: String, read: () -> Any?): Boolean =
    try {
        read()
        true
    } catch (error: IllegalArgumentException) {
        false
    } catch (error: Throwable) {
        throw AssertionError("$what threw $error", error)
    }

/** The dots of the book's stroke (`dots()` in `kotlin_layer.rs`). */
private val dots =
    listOf(
        Dot(1.5f, -2.0f, 0.25f, Tool.Brush, listOf<UShort>(0x0102u, 0x0304u)),
        Dot(3.0f, 4.5f, 1.0f, Tool.Pen, listOf<UShort>(5u, 6u)),
    )

/** The book of every shape, as the core wrote it (`emma()` in `kotlin_layer.rs`). */
private fun checkEmma(book: Book, what: String) {
    expect(book.title == "Emma", "$what: the title")
    expect(book.pages == 474u, "$what: the pages")
    expect(book.id == BookId(7u), "$what: the id")
    expect(book.isbn.contentEquals(bytesOf(9, 7, 8, 0)), "$what: the ISBN")
    expect(book.tags == listOf("novel", "Austen"), "$what: the tags")
    expect(book.cover == Cover_Painted("Hugh Thomson", 1896u), "$what: the cover")
    expect(book.kind == Kind.Poem, "$what: the kind")
    expect(book.rating == 5.toUByte(), "$what: the rating")
    expect(book.by == Author("Jane Austen", 1775.toShort()), "$what: the author")
    expect(book.shelfMark == "AUS-1", "$what: the shelf mark")
    val key = bytesOf(0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef)
    expect(book.key.contentEquals(key + key), "$what: the key")
    expect(book.weight == 0.75, "$what: the weight")
    expect(book.position == 3uL, "$what: the position")
    expect(book.offset == -12L, "$what: the offset")
    expect(book.flags == listOf(true, false, true), "$what: the flags")
    expect(book.notes == listOf("first", null, ""), "$what: the notes")
    expect(book.chapters == listOf<List<UShort>>(listOf(1u, 2u), listOf(), listOf(3u)), "$what: the chapters")
    expect(book.covers == listOf(Cover_Plain, Cover_Printed("blue")), "$what: the covers")
    expect(book.pair == U16StringTuple(2u, "two"), "$what: the pair")
    expect(book.boxed == Author("the editor", null), "$what: the boxed author")
    expect(book.nothing == Unit, "$what: nothing")
    expect(book.stroke == dots, "$what: the stroke")
    expect(book.lastDot == dots[1], "$what: the last dot")
    expect(book.pin == Pin(3u, 0.5), "$what: the pin")
    expect(book.penPath == listOf(dots[0], null, dots[1]), "$what: the pen's path")
    // Unions the `.fbs` names `amboss_<name>`, under the app's names here.
    val sides = Sides(
        left = Cover_Plain,
        right = Cover_Printed("right"),
        on = Cover_Painted("on", 1u),
        `in` = Cover_Printed("in"),
        fb = Cover_Painted("fb", 2u),
    )
    expect(book.sides == sides, "$what: the sides")
    expect(book.sides.`in` == Cover_Printed("in") && book.sides.fb == Cover_Painted("fb", 2u), "$what: `in` and fb")
}

/** The book of defaults, each scalar left out of its bytes (`blank()` in `kotlin_layer.rs`). */
private fun checkBlank(book: Book) {
    expect(book.title == "", "the blank book: the title")
    expect(book.pages == 0u, "the blank book: the pages")
    expect(book.id == BookId(0u), "the blank book: the id")
    expect(book.isbn.contentEquals(ByteArray(4)), "the blank book: the ISBN")
    expect(book.tags.isEmpty(), "the blank book: the tags")
    expect(book.cover == Cover_Plain, "the blank book: the cover")
    expect(book.kind == Kind.Novel, "the blank book: the kind")
    expect(book.rating == null && book.by == null && book.shelfMark == null, "the blank book: the options")
    expect(book.key.contentEquals(ByteArray(16)), "the blank book: the key")
    expect(book.weight == 0.0 && book.position == 0uL && book.offset == 0L, "the blank book: the numbers")
    expect(book.flags.isEmpty() && book.notes.isEmpty() && book.chapters.isEmpty(), "the blank book: the lists")
    expect(book.covers.isEmpty(), "the blank book: the covers")
    expect(book.pair == U16StringTuple(0u, ""), "the blank book: the pair")
    expect(book.boxed == Author("", null), "the blank book: the boxed author")
    expect(book.stroke.isEmpty() && book.lastDot == null && book.penPath.isEmpty(), "the blank book: the dots")
    expect(book.pin == Pin(0u, 0.0), "the blank book: the pin")
    expect(book.sides == Sides(Cover_Plain, Cover_Plain, Cover_Plain, Cover_Plain, Cover_Plain), "the blank book: the sides")
}

/** [depth] tables `Node`, each holding the next at its first slot, written with the runtime's builder. */
private fun nested(depth: Int): ByteArray {
    val builder = com.google.flatbuffers.FlatBufferBuilder(1024)
    var inner = 0
    for (level in 0 until depth) {
        builder.startTable(1)
        if (level > 0) builder.addOffset(0, inner, 0)
        inner = builder.endTable()
    }
    builder.finish(inner)
    return builder.sizedByteArray()
}

/** Where [part] begins in [bytes]: `-1` where it is not in them. */
private fun indexOf(bytes: ByteArray, part: ByteArray): Int =
    (0..bytes.size - part.size).firstOrNull { at -> part.indices.all { bytes[at + it] == part[it] } } ?: -1

private fun readsWhatTheCoreWrote() {
    val found = ShelfModelQueryOutcome_Find.fromBytes(read("find.bin")).value
    checkEmma(found, "find.bin")
    write("add_book.bin", ShelfModelEvent.addBook(found))
    val sent = EventMessage.fromBytes(ShelfModelEvent.addBook(found)).event
    val book = ((sent as Event_ShelfModel).command as ShelfModelCommand_AddBook).book
    checkEmma(book, "the book sent, read back")

    val blank = ShelfModelQueryOutcome_Find.fromBytes(read("find_blank.bin")).value
    checkBlank(blank)
    write("add_blank.bin", ShelfModelEvent.addBook(blank))

    expect(ShelfModelQueryOutcome_Count.fromBytes(read("count.bin")).value == 3u, "count.bin")

    val shelf = ShelfView.fromBytes(read("shelf.bin"))
    expect(shelf.books.size == 1, "shelf.bin: the books")
    checkEmma(shelf.books[0], "shelf.bin: the book")
    expect(shelf.labels == mapOf(Spot(2u, 1u) to "poems", Spot(1u, 9u) to "novels"), "shelf.bin: the labels")
    expect(shelf.byId.keys == setOf(BookId(7u)), "shelf.bin: the books by id")
    checkEmma(shelf.byId.getValue(BookId(7u)), "shelf.bin: the book by id")
    expect(shelf.ids == setOf(BookId(3u), BookId(7u)), "shelf.bin: the ids")
    expect(shelf.spots == setOf(Spot(1u, 9u)), "shelf.bin: the spots")
    expect(shelf.kinds == mapOf(Kind.Poem to 1u, Kind.Essay to 0u), "shelf.bin: the kinds")
    expect(shelf.title == Title("Shelf"), "shelf.bin: the title")
    expect(
        shelf.coversByShelf == mapOf("top" to listOf(Cover_Plain, Cover_Printed("red"))),
        "shelf.bin: the covers by shelf",
    )
    write("label.bin", ShelfModelEvent.label(shelf.labels, shelf.ids, shelf.coversByShelf))
    write(
        "unordered.bin",
        ShelfModelEvent.label(
            linkedMapOf(Spot(9u, 1u) to "c", Spot(1u, 2u) to "a", Spot(5u, 5u) to "b"),
            linkedSetOf(BookId(500u), BookId(3u), BookId(70000u), BookId(7u)),
            emptyMap(),
        ),
    )

    expect(View_Titles.fromBytes(read("titles.bin")).value == listOf("Emma", "Persuasion"), "titles.bin")
    checkEmma(
        View_FirstBook.fromBytes(read("first_book.bin")).value ?: throw AssertionError("first_book.bin holds no book"),
        "first_book.bin",
    )
    expect(View_FirstBook.fromBytes(read("no_first_book.bin")).value == null, "no_first_book.bin")
    expect(View_FirstStroke.fromBytes(read("first_stroke.bin")).value == dots, "first_stroke.bin")
    val shelved = CorePhrase_Shelved("Emma", 3L)
    expect(
        NoticesView.fromBytes(read("notices.bin")) ==
            NoticesView(listOf(shelved, CorePhrase_ShelfEmptied), CorePhrase_ShelfEmptied, Told(shelved, 1u), 2u),
        "notices.bin: each notice its phrase",
    )
    write("off_the_shelf.bin", ShelfModelEvent.addBook(found.copy(pin = Pin(9u, 0.5))))

    expect(
        ErrorMessage.fromBytes(read("not_found.bin")) ==
            ErrorMessage(
                ProcessingError_ShelfModelProcessingError(ShelfModelProcessingError_NotFound(BookId(7u))),
                "Error during processing: there is no book BookId(7)",
            ),
        "not_found.bin",
    )
    expect(
        ErrorMessage.fromBytes(read("refused.bin")) ==
            ErrorMessage(
                ProcessingError_RefusedArgument("ShelfModel::retitle.title (Title)", "a title holds more than blanks"),
                "`ShelfModel::retitle.title (Title)` was refused: a title holds more than blanks",
            ),
        "refused.bin",
    )
    println(
        "read: a book of every shape, a book of defaults, a count, the shelf, the titles, the first book or none, " +
            "the first stroke, the notices as their phrases, two errors",
    )
}

private fun sendsItsCalls() {
    write("clear.bin", ShelfModelEvent.clear())
    expect(
        EventMessage.fromBytes(ShelfModelEvent.clear()) == EventMessage(Event_ShelfModel(ShelfModelCommand_Clear)),
        "clear, read back",
    )
    write(
        "retitle.bin",
        ShelfModelEvent.retitle(Title(" Persuasion "), mapOf(Kind.Essay to 4.toUByte(), Kind.Novel to 1.toUByte())),
    )
    write("blank_title.bin", ShelfModelEvent.retitle(Title("  "), emptyMap()))
    write("count_query.bin", ShelfModelQueries.count(Kind.Essay))
    write("find_query.bin", ShelfModelQueries.find(BookId(7u)))
    write("books_of.bin", ViewArgs.booksOf(Kind.Poem, 2u, Title(" Emma ")))
    expect(
        ViewArgs_BooksOf.fromBytes(ViewArgs.booksOf(Kind.Essay)) == ViewArgs_BooksOf(Kind.Essay, null, null),
        "a view's arguments, read back",
    )
    println("sent: three books, clear, two labels (one unsorted), two retitles, two queries, a view's arguments")
}

private fun refusesWhatItCannotTake() {
    refused("tag_99.bin", "does not know") { ErrorMessage.fromBytes(read("tag_99.bin")) }
    val empty = read("empty.bin")
    refused("an empty table as a found book", "ShelfModelQueryOutcome_Find.value is missing") {
        ShelfModelQueryOutcome_Find.fromBytes(empty)
    }
    refused("an empty table as the titles", "View_Titles.value is missing") { View_Titles.fromBytes(empty) }
    refused("an empty table as an error", "ErrorMessage.error is missing") { ErrorMessage.fromBytes(empty) }
    refused("no bytes", "malformed FlatBuffer") { ShelfModelQueryOutcome_Find.fromBytes(ByteArray(0)) }

    val bytes = read("find.bin")
    var read = 0
    for (length in 0 until bytes.size) {
        if (readOrRefused("the first $length bytes") { ShelfModelQueryOutcome_Find.fromBytes(bytes.copyOf(length)) }) read += 1
    }
    refused("the first half of the book's bytes", "malformed FlatBuffer") {
        ShelfModelQueryOutcome_Find.fromBytes(bytes.copyOf(bytes.size / 2))
    }
    var changedRead = 0
    var changedRefused = 0
    for (index in bytes.indices) {
        for (value in intArrayOf(0x00, 0x01, 0x7f, 0x80, 0xff)) {
            val changed = bytes.copyOf()
            changed[index] = value.toByte()
            if (readOrRefused("the book's bytes, byte $index $value") { ShelfModelQueryOutcome_Find.fromBytes(changed) }) {
                changedRead += 1
            } else {
                changedRefused += 1
            }
        }
    }

    val title = indexOf(bytes, "Emma".toByteArray())
    expect(title >= 4 && bytes.copyOfRange(title - 4, title).contentEquals(bytesOf(4, 0, 0, 0)), "the title's string is found")
    val notUtf8 = bytes.copyOf()
    notUtf8[title + 1] = 0xff.toByte()
    refused("a title not UTF-8", "not UTF-8") { ShelfModelQueryOutcome_Find.fromBytes(notUtf8) }
    val surrogate = bytes.copyOf()
    bytesOf(0xed, 0xa0, 0x80).copyInto(surrogate, title + 1)
    refused("a title holding a surrogate", "not UTF-8") { ShelfModelQueryOutcome_Find.fromBytes(surrogate) }
    val unended = bytes.copyOf()
    unended[title + 4] = 'x'.code.toByte()
    refused("a title without its terminator", "terminator") { ShelfModelQueryOutcome_Find.fromBytes(unended) }

    var node: Node? = Node.fromBytes(nested(64))
    var depth = 0
    while (node != null) {
        depth += 1
        node = node.next
    }
    expect(depth == 64, "tables nested 64 deep are read")
    refused("tables nested 65 deep", "deeper than the limit") { Node.fromBytes(nested(65)) }
    refused("tables nested 100 000 deep", "deeper than the limit") { Node.fromBytes(nested(100_000)) }
    println(
        "refused: an unknown member, three missing fields, no bytes; of ${bytes.size} prefixes $read read, " +
            "the rest refused; of ${bytes.size * 5} changed bytes $changedRead read, $changedRefused refused; " +
            "a string not UTF-8, a surrogate, a string without its terminator; tables nested 65 and 100 000 deep",
    )
}

/**
 * The core's shell functions as this side reaches them without a native
 * library: a call's arguments are written for the core to read
 * (`shell_fn_<kind>_args.bin`), its result is what the core wrote for
 * these very arguments (`shell_fn_<kind>_result.bin`).
 */
private val core = ShellCall { kind, args ->
    write("shell_fn_${kind}_args.bin", args)
    read("shell_fn_${kind}_result.bin")
}

private fun callsTheShellFunctions() {
    val fns = ShellFns(core)
    expect(fns.shelfWidth(3u, 12.5) == 37.5, "shelf_width's value")
    expect(fns.corner() == Point(0.0, 0.0), "corner's value, called without arguments")
    expect(fns.stoodMs(1_250L) == 3_750L, "stood_ms's value, the clock the core's")
    expect(fns.scaled(Point(2.0, 3.0), Scale(2.0)) == Point(4.0, 6.0), "scaled's point")
    expect(fns.partWidth(90.0, 4u) == 22.5, "part_width's value")
    expect(fns.initials(listOf("Emma", "", "Persuasion"), " · ") == "E · P", "initials of a list of strings")
    expect(
        fns.nearest(listOf(Point(9.0, 9.0), Point(1.0, 2.0), Point(-7.0, 0.0)), Point(0.0, 0.0)) == Point(1.0, 2.0),
        "the nearest of a list of tables",
    )

    val lift = fns.lift(Size(30.0, 40.0), Point(30.0, 40.0), Point(0.0, 0.0))
    expect(
        lift ==
            Lift(
                target = Point(0.0, 0.0),
                isFlat = false,
                progress = 1.0,
                foldPoint = Point(15.0, 20.0),
                foldNormal = Point(-0.6, -0.8),
                resting = listOf(Point(0.0, 0.0), Point(30.0, 0.0), Point(30.0, 40.0), Point(0.0, 40.0)),
                lifted = listOf(Point(30.0, 40.0), Point(15.0, 20.0), Point(0.0, 0.0)),
                flap = listOf(Point(-30.0, -40.0), Point(0.0, -40.0), Point(0.0, 0.0), Point(-30.0, 0.0)),
                back = Turn(0.0, -0.8, 0.8, 0.0, -30.0, -40.0),
            ),
        "a lift, a table with vectors: $lift",
    )

    // A value held between calls: passed in, handed back changed.
    val edited = fns.edited(EditorBase(Stamp_Shelved(4uL), emptySet()), 1uL)
    expect(
        edited == Edited(EditorBase(Stamp_Edited(1uL), setOf(Stamp_Shelved(4uL))), Stamp_Shelved(4uL)),
        "an editor's base after an edit: $edited",
    )
    expect(fns.takes(edited.base, Stamp_Shelved(5uL)), "another's change is taken")

    // Parameters the `.fbs` names `amboss_left` and `amboss_right`.
    expect(fns.later(left = Stamp_Shelved(9uL), right = Stamp_Edited(1uL)) == Stamp_Edited(1uL), "the later stamp")

    // Fields and parameters named as a layer's libraries and packages.
    val sheet = Sheet(flat = true, core = 2u, typed = 300u, kotlin = -4, java = -500, com = -80_000)
    val wrapping = fns.wrapped(sheet, 2u, "kept", listOf("a", "b"), 9u, ULong.MAX_VALUE)
    expect(
        wrapping == Wrapping(sheet, listOf(sheet, sheet), "kept", listOf("a", "b"), 9u, ULong.MAX_VALUE),
        "a wrapping, its fields named flat, core, typed, kotlin, java and com: $wrapping",
    )

    // An argument the core refuses: the call throws, and the function with it.
    class Refused : RuntimeException("the core refused the call")
    val refusing = ShellFns { _, args ->
        write("shell_fn_refused_args.bin", args)
        throw Refused()
    }
    val thrown = try {
        refusing.scaled(Point(2.0, 3.0), Scale(0.0))
        null
    } catch (refused: Refused) {
        refused
    }
    expect(thrown != null, "a call's failure is the function's")
    println("called: twelve shell functions by their kinds, each result read; a refused call thrown")
}

/** The open's answer the core wrote, read; the views named at an open, written. */
private fun readsTheOpensAnswer() {
    val constants = ShelfConstants(
        listOf(Swatch(200u, 40u, 40u), Swatch(40u, 160u, 60u), Swatch(30u, 60u, 220u)),
        12u,
        "A5",
    )
    val opened = OpenAnswer.fromBytes(read("open_answer.bin"))
    expect(opened.constants == constants, "open_answer.bin: the constants")
    val views = (opened.outcome as? OpenOutcome_Opened)?.views
        ?: throw AssertionError("open_answer.bin: an open that failed")
    expect(views.size == 2, "open_answer.bin: two views")
    expect(views[0].argsDigest == null, "open_answer.bin: no arguments' digest")
    expect(views[0].bytes.contentEquals(byteArrayOf(1, 2, 3)), "open_answer.bin: the first view's bytes")
    expect(views[0].digest.contentEquals(ByteArray(16) { 7 }), "open_answer.bin: the first view's digest")
    expect(views[1].argsDigest?.contentEquals(ByteArray(16) { 9 }) == true, "open_answer.bin: the arguments' digest")
    expect(views[1].bytes.contentEquals(byteArrayOf(4, 5)), "open_answer.bin: the second view's bytes")

    val failed = OpenAnswer.fromBytes(read("failed_answer.bin"))
    expect(failed.constants == constants, "failed_answer.bin: the constants")
    expect(
        failed.outcome ==
            OpenOutcome_Failed(
                ProcessingError_Malformed("no OpenMessage"),
                "A shell's bytes are no message of the schema: no OpenMessage",
                OpenFailure.NewerVersion,
                false,
            ),
        "failed_answer.bin: the failure",
    )
    write(
        "open_views.bin",
        ShellOpen.views(
            listOf(
                OpenView(views[0].kind, ByteArray(0)),
                OpenView(views[1].kind, ViewArgs.booksOf(Kind.Poem, 2u)),
            ),
        ),
    )
    println("opened: the constants and two views, a failure; two views named")
}

// What the fixture's Swift layer sent (`tests/swift_layer.rs`), FlatBuffers-Swift's tables without fields
// – a vtable of 2 bytes – among it: the layer reads them as the core does.
private fun readsWhatTheSwiftLayerSent() {
    expect(
        EventMessage.fromBytes(read("swift_clear.bin")) == EventMessage(Event_ShelfModel(ShelfModelCommand_Clear)),
        "swift_clear.bin",
    )
    expect(
        EventMessage.fromBytes(read("swift_label.bin")) ==
            EventMessage(
                Event_ShelfModel(
                    ShelfModelCommand_Label(mapOf(), setOf(), mapOf("top" to listOf(Cover_Plain, Cover_Printed("red")))),
                ),
            ),
        "swift_label.bin",
    )
    println("read: a command without fields and a union's member without fields, as the Swift layer sent them")
}

/** Every way Kotlin prints the value, in what holds it too. */
private fun prints(value: Any?): List<String> =
    listOf(
        "$value",
        value.toString(),
        String.format("%s", value),
        "" + value,
        listOf(value).toString(),
        mapOf("key" to value).toString(),
        (value to 1).toString(),
        arrayOf(value).contentToString(),
        Result.success(value).toString(),
        StringBuilder().append(value).toString(),
    )

// The case of withheld values (`#[amboss::withheld]`): every value whole,
// each withheld one printed as its type's name – a union's member and an
// enum's entry not named either.
private fun printsNoWithheldValue() {
    val held = View_WallCase.fromBytes(read("wall_case.bin")).value ?: throw AssertionError("no case")
    val key = CaseKey(bytesOf(171, 205, 239))
    val combination = Combination(4711u, 8128u)
    expect(held.key.value.contentEquals(key.value), "the key is read whole")
    expect(held.motto.value.words == listOf("sesame"), "the motto is read whole")
    expect(held.loan.borrower == "Ada Lovelace" && held.loan.until == 1815uL, "the loan is read whole")
    expect(held.loan.key.value.contentEquals(key.value), "the loan's key is read whole")
    expect(held.hinge == Hinge(combination, 3u), "the combination is read whole")
    expect(held.combinations == listOf(combination), "equal combinations are equal")
    expect(combination != Combination(4711u, 8129u), "another combination is another")
    expect(combination.hashCode() == Combination(4711u, 8128u).hashCode(), "equal ones hash alike")
    expect(held.shades == listOf(Shade.Light, Shade.Dark) && Shade.Dark.name == "Dark", "the shades are read whole")
    expect(held.access == Access_Word("swordfish"), "the access is read whole")
    expect(held.accesses[1] == null && held.accesses[2] == Access_Open, "the accesses are read whole")
    expect(held.loan == held.loan.copy() && held.loan != held.loan.copy(until = null), "a loan is compared whole")
    write("seal_case.bin", ShelfModelEvent.sealCase(held, key, listOf(key), Access_Word("swordfish")))
    write("seal_case_query.bin", ShelfModelQueries.wayIn())

    expect(key.toString() == "CaseKey(withheld)", "`$key` is the key's name")
    expect("$combination" == "Combination(withheld)", "`$combination` is the combination's name")
    val named =
        listOf(
            "CaseKey(withheld)" to key,
            "Motto(withheld)" to held.motto,
            "Loan(withheld)" to held.loan,
            "Combination(withheld)" to combination,
            "Shade(withheld)" to held.shade,
            "Access(withheld)" to held.access,
            "Access(withheld)" to Access_Open,
            "Access(withheld)" to Access_Key(key),
            "CaseKey(withheld)" to held.spare,
            "Loan(withheld)" to held.lastLoan,
            "Access(withheld)" to held.accesses,
            "CaseKey(withheld)" to held.keys,
            "CaseKey(withheld)" to held.byShelf,
            "CaseKey(withheld)" to held.pair,
            "CaseKey(withheld)" to held.state,
            "Loan(withheld)" to held.states,
            "Combination(withheld)" to held.hinge,
            "CaseKey(withheld)" to Result.success(key),
            "Access(withheld)" to Result.failure<CaseKey>(IllegalStateException("${held.access}")),
            "CaseKey(withheld)" to EventMessage.fromBytes(read("seal_case.bin")),
            "Access(withheld)" to ShelfModelQueryOutcome_WayIn(held.access),
            "CaseKey(withheld)" to held,
        )
    for ((name, value) in named) {
        for (text in prints(value)) expect(text.contains(name), "`$text` holds `$name`")
    }
    expect("$held".contains("east wall"), "what is not withheld is printed")
    File(folder, "printed.txt").writeText(named.flatMap { prints(it.second) }.joinToString("\n"))
    println("read whole, sent back, printed without a value: the case")
}

fun main(arguments: Array<String>) {
    folder = File(arguments[0])
    readsWhatTheCoreWrote()
    readsWhatTheSwiftLayerSent()
    readsTheOpensAnswer()
    sendsItsCalls()
    refusesWhatItCannotTake()
    callsTheShellFunctions()
    printsNoWithheldValue()
}
