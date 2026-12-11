import Foundation

/// What Rust reads of a list of tags (`tags_of`): those that begin with
/// `prefix`, each ended by a zero byte. Read as bytes: a tag is what it is
/// made of, not how it looks. One that holds a zero byte cannot be told, and
/// none of this app's does – a tag comes as a C string.
func listed(_ tags: [Data], beginningWith prefix: String) -> Data {
    tags.filter { $0.starts(with: prefix.utf8) && !$0.contains(0) }
        .reduce(into: Data()) { list, tag in
            list.append(tag)
            list.append(0)
        }
}
