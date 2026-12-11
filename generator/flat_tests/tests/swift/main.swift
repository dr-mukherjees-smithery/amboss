// The Swift side of `tests/swift_layer.rs`, compiled beside the fixture's
// Swift typed layer and flatc's code against FlatBuffers-Swift: it writes
// what it sends into the folder it is handed for the core to read – a
// command without fields and a union's member without fields, which
// FlatBuffers-Swift's builder writes as tables of a vtable of 2 bytes, and
// a set and a map in the order Swift's `Set` and `Dictionary` hand them.
// It reads the case of withheld values the core wrote, sends it back whole
// and writes how it prints, in every way Swift prints a value.

import Foundation

let folder = URL(fileURLWithPath: CommandLine.arguments[1])

func write(_ name: String, _ bytes: [UInt8]) {
    do {
        try Data(bytes).write(to: folder.appendingPathComponent(name))
    } catch {
        fatalError("\(name) is not written: \(error)")
    }
}

write("clear.bin", ShelfModelEvent.clear())
write("label.bin", ShelfModelEvent.label(labels: [:], ids: [], covers: ["top": [.plain, .printed("red")]]))
write("unordered.bin", ShelfModelEvent.label(
    labels: [Spot(row: 9, column: 1): "c", Spot(row: 1, column: 2): "a", Spot(row: 5, column: 5): "b"],
    ids: [BookId(rawValue: 500), BookId(rawValue: 3), BookId(rawValue: 70_000), BookId(rawValue: 7)],
    covers: [:]))
print("sent: a command without fields, a union's member without fields, a set and a map unsorted")

// The case of withheld values (`#[amboss::withheld]`): read whole, sent
// back as it was read, printed – each way Swift prints a value – with every
// withheld value as its type's name.

func read(_ name: String) -> [UInt8] {
    do {
        return try [UInt8](Data(contentsOf: folder.appendingPathComponent(name)))
    } catch {
        fatalError("\(name) is not read: \(error)")
    }
}

func expect(_ holds: Bool, _ what: String) {
    if !holds {
        fatalError("not so: \(what)")
    }
}

/// What a mirror of the value shows, its children's mirrors too.
func mirrored(_ value: Any) -> String {
    let mirror = Mirror(reflecting: value)
    let children = mirror.children.map { child in
        "\(child.label ?? "-"): \(mirrored(child.value))"
    }
    return "\(value) [\(children.joined(separator: ", "))]"
}

/// Every way Swift prints the value: interpolated, described, reflected,
/// dumped, mirrored, printed, printed to debug.
func prints<T>(_ value: T) -> [String] {
    var dumped = ""
    dump(value, to: &dumped)
    var printed = ""
    print(value, to: &printed)
    var debugPrinted = ""
    debugPrint(value, to: &debugPrinted)
    return [
        "\(value)", String(describing: value), String(reflecting: value), dumped, mirrored(value),
        printed, debugPrinted,
    ]
}

func wallCase() -> Case {
    do {
        guard let wallCase = try View_WallCase(read("wall_case.bin")).value else {
            fatalError("the core wrote no case")
        }
        return wallCase
    } catch {
        fatalError("the case is not read: \(error)")
    }
}

let held = wallCase()
let key = CaseKey(rawValue: [171, 205, 239])
let combination = Combination(left: 4711, right: 8128)
let loan = Loan(borrower: "Ada Lovelace", until: 1815, key: key)
expect(held.key == key && held.key.rawValue == [171, 205, 239], "the key is read whole")
expect(held.key != CaseKey(rawValue: [171, 205, 238]), "another key is another")
expect(Set(held.keys) == [key], "equal keys hash alike")
expect(held.motto.rawValue.words == ["sesame"], "the motto is read whole")
expect(held.loan == loan && held.loan.borrower == "Ada Lovelace", "the loan is read whole")
expect(held.hinge.combination == combination, "the combination is read whole")
expect(held.shades == [.light, .dark], "the shades are read whole")
expect(held.access == .word(word: "swordfish"), "the access is read whole")
expect(held.states.last == .lent(loan: loan, shade: .dark), "the state is read whole")
write(
    "seal_case.bin",
    ShelfModelEvent.sealCase(case: held, key: key, spares: [key], access: .word(word: "swordfish")))

struct Refused: Error {
    let access: Access
}
let opened: Result<CaseKey, Refused> = .success(key)
let refused: Result<CaseKey, Refused> = .failure(Refused(access: held.access))
let ways: [(String, [String])] = [
    ("CaseKey(withheld)", prints(key)),
    ("Motto(withheld)", prints(held.motto)),
    ("Loan(withheld)", prints(loan)),
    ("Combination(withheld)", prints(combination)),
    ("Shade(withheld)", prints(held.shade)),
    ("Access(withheld)", prints(held.access)),
    ("CaseKey(withheld)", prints(held.spare)),
    ("Access(withheld)", prints(held.accesses)),
    ("CaseKey(withheld)", prints(held.keys)),
    ("CaseKey(withheld)", prints(held.byShelf)),
    ("CaseKey(withheld)", prints(held.pair)),
    ("CaseKey(withheld)", prints(held.state)),
    ("Loan(withheld)", prints(held.states)),
    ("Combination(withheld)", prints(held.hinge)),
    ("CaseKey(withheld)", prints(opened)),
    ("Access(withheld)", prints(refused)),
    ("CaseKey(withheld)", prints(held)),
]
for (name, texts) in ways {
    for text in texts {
        expect(text.contains(name), "`\(text)` holds `\(name)`")
    }
}
for text in [prints(key)[0], prints(key)[1], prints(key)[2]] {
    expect(text == "CaseKey(withheld)", "`\(text)` is the key's name and \"withheld\"")
}
expect(prints(held)[0].contains("east wall"), "what is not withheld is printed")
expect(Mirror(reflecting: loan).children.isEmpty, "a mirror of a withheld value has no children")
write("printed.txt", [UInt8](ways.flatMap { $0.1 }.joined(separator: "\n").utf8))
print("read whole, sent back, printed without a value: the case")
