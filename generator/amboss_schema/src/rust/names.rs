//! The Rust names of the typed layer: an app's own – a type's, a field's,
//! a variant's, a command's –, kept as the app spells them, a keyword as a
//! raw identifier (`r#type`); and the modules the layer sends with, named
//! after the model in snake case (`ShelfModel` sends
//! `shelf_model_event`).

/// Rust's keywords, strict and reserved (edition 2024): a name of one is
/// written raw.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "try", "type",
    "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The keywords no raw identifier can be.
const NOT_RAW: &[&str] = &["crate", "self", "Self", "super", "_"];

/// The name without a raw identifier's `r#` – as the schema and a
/// `syn::Ident`'s text spell it.
pub(crate) fn unraw(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// The layer's identifier for the name: a keyword raw (`type` is
/// `r#type`).
pub fn rust_ident(name: &str) -> String {
    let name = unraw(name);
    if KEYWORDS.contains(&name) && !NOT_RAW.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

/// The name in snake case: `ShelfModel` is `shelf_model`, `HTTPModel`
/// `http_model`.
pub fn rust_snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for (index, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let next_lower = chars
                .get(index + 1)
                .is_some_and(|next| next.is_ascii_lowercase());
            let starts_word = match previous {
                Some(before) if before.is_ascii_uppercase() => next_lower,
                Some(before) => before != '_',
                None => false,
            };
            if starts_word {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
        previous = Some(c);
    }
    out
}

/// The module a model's calls of one kind are sent from:
/// `<model>_event`, `<model>_queries`.
pub fn rust_calls_module(model: &str, word: &str) -> String {
    format!("{}_{word}", rust_snake(model))
}
