// What `listed` answers of a list of tags, printed as hex – read by
// `tests/swift_tags.rs`.

import Foundation

func show(_ name: String, _ tags: [Data], _ prefix: String = "app.ephemeral.") {
    let bytes = listed(tags, beginningWith: prefix)
    print(name, bytes.map { String(format: "%02x", $0) }.joined())
}

func tags(_ names: String...) -> [Data] { names.map { Data($0.utf8) } }

show("none", [])
show("others", tags("leaf_1", "app.ephemeral", "other.app.ephemeral.1", "APP.ephemeral.1", ""))
show("listed", tags("app.ephemeral.2", "leaf_1", "app.ephemeral.1", "app.ephemeral."))
show("no text", [Data([0xFF, 0xFE]), Data("app.ephemeral.1".utf8)])
show("a zero byte", [Data("app.ephemeral.1\u{0}leaf_1".utf8), Data("app.ephemeral.2".utf8)])
// One letter, two spellings: `é`, and `e` with its accent.
show("as bytes", [Data("\u{e9}.1".utf8), Data("e\u{301}.2".utf8)], "\u{e9}.")
