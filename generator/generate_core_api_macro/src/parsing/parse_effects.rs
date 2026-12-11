use std::time::Duration;

use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use syn::{FnArg, Item, Path, TraitItem, Type};

#[derive(Debug)]
pub(crate) struct ParsedEffect {
    pub(crate) trait_ident: PascalCaseIdent,
    /// The methods the domain triggers: its reads, writes and actions.
    /// The `inline` ones are called inside the domain call and the
    /// `runtime` ones by the runtime, so neither is parsed further – they
    /// may take borrowed arguments and return any type (the clock's
    /// `fn now_ms(&self) -> i64`).
    pub(crate) methods: Vec<ParsedEffectMethod>,
    pub(crate) _module_path: Path,
    /// The trait has an `#[effect(inline)]` method: a command, a query or
    /// a view may take the capability as an argument and call it under
    /// its locks.
    pub(crate) inline: bool,
    /// Every method is `#[effect(inline)]` (the clock, the text measure):
    /// the trait itself may be the argument. One with other methods too is
    /// taken by its inline view (`&impl InlineCryptoEffects`).
    pub(crate) only_inline: bool,
    /// The trait has an `#[effect(read)]` method: a view or a query that
    /// borrows no model may take it by its read view and call the read.
    pub(crate) read: bool,
    /// Every method is `#[effect(inline)]` or `#[effect(read)]`: the trait
    /// itself is its read view.
    pub(crate) only_inline_or_read: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffectMethodReceiver {
    Ref,
    RefMut,
}

/// What a capability's method is, declared on it with
/// `#[effect(inline | read | write | action | runtime)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    /// Fast, asks nobody, reads nothing another writer changes: called
    /// inside the domain call, under the lock.
    Inline,
    /// Changes nothing outside: any time, in parallel.
    Read,
    /// Brings the outside to a state, repeating it is harmless: only
    /// inside a job run.
    Write,
    /// Happens once, cannot be repeated or undone: at once, one in flight
    /// per id, always a result.
    Action,
    /// The runtime's own call (the app state's writes): the domain has no
    /// trigger for it.
    Runtime,
}

/// An `#[effect(…)]` mark: the kind and what the kind may declare.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectMark {
    pub kind: EffectKind,
    /// `timeout = "30 s"` on a read or an action.
    pub timeout: Option<Duration>,
    /// `retries = 2` on a read: tried again after it answered an error.
    pub retries: u32,
    /// `pause = "200 ms"` on a read: before each retry.
    pub pause: Duration,
    /// `by_id = product` or `by_id = (peer, file)` on an action: the
    /// parameters that make the id one action is in flight for.
    pub by_id: Vec<syn::Ident>,
}

impl EffectMark {
    /// A mark of `kind` that declares nothing more.
    pub fn of(kind: EffectKind) -> Self {
        Self {
            kind,
            timeout: None,
            retries: 0,
            pause: Duration::ZERO,
            by_id: Vec::new(),
        }
    }
}

const EFFECT_MARK_FORMS: &str = "`#[effect(inline)]`, `#[effect(read)]` (optional `timeout = \"30 s\"`, `retries = 2`, `pause = \"200 ms\"`), `#[effect(write)]`, `#[effect(action)]` (optional `by_id = parameter` or `by_id = (parameter, parameter)`, `timeout = \"10 min\"`), `#[effect(runtime)]`";

impl syn::parse::Parse for EffectMark {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let refused = |spanned: &dyn quote::ToTokens, why: &str| {
            syn::Error::new_spanned(
                spanned,
                format!("{why}: an effect is marked {EFFECT_MARK_FORMS}"),
            )
        };
        let kind_ident: syn::Ident = input.parse().map_err(|error| {
            syn::Error::new(
                error.span(),
                format!("the kind is missing: an effect is marked {EFFECT_MARK_FORMS}"),
            )
        })?;
        let kind = match kind_ident.to_string().as_str() {
            "inline" => EffectKind::Inline,
            "read" => EffectKind::Read,
            "write" => EffectKind::Write,
            "action" => EffectKind::Action,
            "runtime" => EffectKind::Runtime,
            _ => return Err(refused(&kind_ident, "no effect kind")),
        };
        let mut mark = EffectMark::of(kind);
        while input.peek(syn::Token![,]) {
            input.parse::<syn::Token![,]>()?;
            if input.is_empty() {
                break;
            }
            let value: syn::MetaNameValue = input.parse()?;
            let name = value
                .path
                .get_ident()
                .map(ToString::to_string)
                .unwrap_or_default();
            match (kind, name.as_str()) {
                (EffectKind::Read | EffectKind::Action, "timeout") => {
                    mark.timeout = Some(duration_of(&value.value).ok_or_else(|| {
                        refused(&value, "a timeout is a number and `ms`, `s` or `min`")
                    })?);
                }
                (EffectKind::Read, "pause") => {
                    mark.pause = duration_of(&value.value).ok_or_else(|| {
                        refused(&value, "a pause is a number and `ms`, `s` or `min`")
                    })?;
                }
                (EffectKind::Read, "retries") => {
                    let syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Int(retries),
                        ..
                    }) = &value.value
                    else {
                        return Err(refused(&value, "retries are a whole number"));
                    };
                    mark.retries = retries.base10_parse()?;
                }
                (EffectKind::Action, "by_id") => {
                    let parameter = |part: &syn::Expr| match part {
                        syn::Expr::Path(path) => path.path.get_ident().cloned(),
                        _ => None,
                    };
                    let by_id: Option<Vec<syn::Ident>> = match &value.value {
                        syn::Expr::Tuple(tuple) => tuple.elems.iter().map(parameter).collect(),
                        syn::Expr::Paren(paren) => parameter(&paren.expr).map(|ident| vec![ident]),
                        single => parameter(single).map(|ident| vec![ident]),
                    };
                    mark.by_id = by_id
                        .filter(|by_id| !by_id.is_empty())
                        .ok_or_else(|| refused(&value, "an id is a parameter or several"))?;
                }
                _ => {
                    return Err(refused(
                        &value,
                        &format!("`{name}` is nothing an `{kind_ident}` effect declares"),
                    ));
                }
            }
        }
        if !input.is_empty() {
            return Err(input.error(format!("an effect is marked {EFFECT_MARK_FORMS}")));
        }
        Ok(mark)
    }
}

/// `"30 s"`, `"200 ms"`, `"10 min"` as a duration.
fn duration_of(value: &syn::Expr) -> Option<Duration> {
    let syn::Expr::Lit(syn::ExprLit {
        lit: syn::Lit::Str(text),
        ..
    }) = value
    else {
        return None;
    };
    let text = text.value();
    let (number, unit) = text.trim().split_once(' ')?;
    let number: u64 = number.parse().ok()?;
    match unit.trim() {
        "ms" => Some(Duration::from_millis(number)),
        "s" => Some(Duration::from_secs(number)),
        "min" => Some(Duration::from_secs(number * 60)),
        _ => None,
    }
}

/// The `#[effect(…)]` mark of a trait's method, read by the attribute's
/// last path segment (`#[amboss_generator::effect(read)]` too). A method
/// without one is an error: every method of a capability says what it is.
pub fn effect_mark(trait_ident: &syn::Ident, method: &syn::TraitItemFn) -> syn::Result<EffectMark> {
    let attribute = method
        .attrs
        .iter()
        .find(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "effect")
        })
        .ok_or_else(|| {
            syn::Error::new_spanned(
                &method.sig.ident,
                format!(
                    "`{trait_ident}::{}` does not say what kind of effect it is: mark it {EFFECT_MARK_FORMS}",
                    method.sig.ident
                ),
            )
        })?;
    let mark: EffectMark = attribute.parse_args()?;
    check_mark(&mark, &method.sig)?;
    Ok(mark)
}

/// What a mark needs of its method: an id's parameters exist; a timeout
/// or retries only on a method that is not `async`.
pub fn check_mark(mark: &EffectMark, signature: &syn::Signature) -> syn::Result<()> {
    mark.by_id.iter().try_for_each(|by| {
        parameter_names(signature)
            .any(|name| name == *by)
            .then_some(())
            .ok_or_else(|| {
                syn::Error::new_spanned(
                    by,
                    format!("`by_id = {by}` names no parameter of `{}`", signature.ident),
                )
            })
    })?;
    if signature.asyncness.is_some() && (mark.timeout.is_some() || mark.retries > 0) {
        return Err(syn::Error::new_spanned(
            &signature.ident,
            format!(
                "`{}` is async: a `timeout` or `retries` is for a blocking method",
                signature.ident
            ),
        ));
    }
    Ok(())
}

/// The names of a method's parameters, without the receiver.
fn parameter_names(signature: &syn::Signature) -> impl Iterator<Item = syn::Ident> + '_ {
    signature.inputs.iter().filter_map(|input| match input {
        FnArg::Typed(typed) => match &*typed.pat {
            syn::Pat::Ident(pat) => Some(pat.ident.clone()),
            _ => None,
        },
        FnArg::Receiver(_) => None,
    })
}

#[derive(Debug)]
pub(crate) struct ParsedEffectMethod {
    pub(crate) fn_ident: SnakeCaseIdent,
    pub(crate) inputs: Vec<Type>,
    pub(crate) ok_type: Type,
    pub(crate) err_type: Type,
    pub(crate) _receiver: EffectMethodReceiver,
    pub(crate) is_async: bool,
    /// A read, a write or an action, with what it declares.
    pub(crate) mark: EffectMark,
    /// Where the `by_id` parameters stand among `inputs`.
    pub(crate) by_id_places: Vec<usize>,
}

pub(crate) fn parse_effects(parsed_files: &[ParsedFile]) -> syn::Result<Vec<ParsedEffect>> {
    parsed_files
        .iter()
        .map(|parsed_file| {
            let ast = parse_source(&parsed_file.source_code.0).unwrap_or_else(|error| {
                panic!(
                    "cannot parse the effect definition file {:#?}: {error}",
                    parsed_file.base_path
                )
            });
            ast.items
                .iter()
                .filter_map(|item| match item {
                    Item::Trait(trait_item) => Some(trait_item),
                    _ => None,
                })
                .map(|trait_item| {
                    let marked = trait_item
                        .items
                        .iter()
                        .filter_map(|item| match item {
                            TraitItem::Fn(method) => Some(method),
                            _ => None,
                        })
                        .map(|method| {
                            effect_mark(&trait_item.ident, method).map(|mark| (method, mark))
                        })
                        .collect::<syn::Result<Vec<_>>>()?;
                    Ok(ParsedEffect {
                        trait_ident: trait_item.ident.clone().into(),
                        inline: marked
                            .iter()
                            .any(|(_, mark)| mark.kind == EffectKind::Inline),
                        only_inline: marked
                            .iter()
                            .all(|(_, mark)| mark.kind == EffectKind::Inline),
                        read: marked.iter().any(|(_, mark)| mark.kind == EffectKind::Read),
                        only_inline_or_read: marked.iter().all(|(_, mark)| {
                            matches!(mark.kind, EffectKind::Inline | EffectKind::Read)
                        }),
                        methods: marked
                            .into_iter()
                            .filter(|(_, mark)| {
                                !matches!(mark.kind, EffectKind::Inline | EffectKind::Runtime)
                            })
                            .map(|(method, mark)| triggered_method(method, mark))
                            .collect(),
                        _module_path: parsed_file.base_path.clone(),
                    })
                })
                .collect::<syn::Result<Vec<_>>>()
        })
        .collect::<syn::Result<Vec<_>>>()
        .map(|effects| effects.into_iter().flatten().collect())
}

/// A read, a write or an action as the generator makes its trigger and
/// its dispatch from.
fn triggered_method(trait_fn: &syn::TraitItemFn, mark: EffectMark) -> ParsedEffectMethod {
    let (ok_type, err_type) = parse_result_types(&trait_fn.sig.output);
    let names: Vec<syn::Ident> = parameter_names(&trait_fn.sig).collect();
    ParsedEffectMethod {
        fn_ident: trait_fn.sig.ident.clone().into(),
        inputs: trait_fn
            .sig
            .inputs
            .iter()
            .filter_map(|arg| match arg {
                FnArg::Receiver(_) => None,
                FnArg::Typed(pat_type) => Some((*pat_type.ty).clone()),
            })
            .collect(),
        ok_type,
        err_type,
        _receiver: extract_receiver(&trait_fn.sig.inputs),
        is_async: trait_fn.sig.asyncness.is_some(),
        by_id_places: mark
            .by_id
            .iter()
            .filter_map(|by| names.iter().position(|name| name == by))
            .collect(),
        mark,
    }
}

fn extract_receiver(
    inputs: &syn::punctuated::Punctuated<FnArg, syn::token::Comma>,
) -> EffectMethodReceiver {
    match inputs.first() {
        Some(FnArg::Receiver(receiver)) => {
            if receiver.reference.is_none() {
                panic!(
                    "Effect trait methods must take '&self' or '&mut self' as the first parameter"
                );
            }
            if receiver.mutability.is_some() {
                EffectMethodReceiver::RefMut
            } else {
                EffectMethodReceiver::Ref
            }
        }
        _ => panic!("Effect trait methods must take '&self' or '&mut self' as the first parameter"),
    }
}

fn parse_result_types(return_type: &syn::ReturnType) -> (Type, Type) {
    match return_type {
        syn::ReturnType::Type(_, tipe) => extract_result_types(tipe),
        syn::ReturnType::Default => {
            panic!("Effect trait methods must return Result<Ok, Err>; missing return type")
        }
    }
}

fn extract_result_types(ty: &Type) -> (Type, Type) {
    if let Type::Path(type_path) = ty
        && let Some(segment) = type_path.path.segments.last()
        && segment.ident == "Result"
        && let syn::PathArguments::AngleBracketed(angle_bracketed) = &segment.arguments
    {
        let mut args_iter = angle_bracketed.args.iter();
        let ok = args_iter
            .next()
            .unwrap_or_else(|| panic!("Expected Ok type in Result for effect method"));
        let err = args_iter
            .next()
            .unwrap_or_else(|| panic!("Expected Err type in Result for effect method"));
        if args_iter.next().is_some() {
            panic!("Result in effect method must have exactly two type arguments");
        }
        let ok_ty = match ok {
            syn::GenericArgument::Type(ty) => ty.clone(),
            _ => panic!("Unsupported Ok type in Result for effect method"),
        };
        let err_ty = match err {
            syn::GenericArgument::Type(ty) => ty.clone(),
            _ => panic!("Unsupported Err type in Result for effect method"),
        };
        return (ok_ty, err_ty);
    }
    panic!("Effect trait methods must return Result<Ok, Err>; found incompatible return type");
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::{
        extract_type::SnakeCaseIdent, read_rust_files::read_rust_file_content,
    };
    use pretty_assertions::assert_eq;

    use super::parse_effects;
    use crate::parsing::bundled_contracts::read_effect_files;
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;

    #[test]
    fn parse_single_trait() {
        let parsed_files =
            read_rust_file_content(vec!["../tests/effect_of_something_file/mod.rs".to_string()])
                .expect("expected test fixture to load");

        let parsed_effects = parse_effects(&parsed_files).expect("every method marked");

        assert_eq!(1, parsed_effects.len());
        assert_eq!(
            PascalCaseIdent::from("UiEffects"),
            parsed_effects[0].trait_ident
        );
        assert_eq!(4, parsed_effects[0].methods.len());
        assert_eq!(
            SnakeCaseIdent::from("display_alarm"),
            parsed_effects[0].methods[0].fn_ident
        );
        assert_eq!(
            SnakeCaseIdent::from("display_choice_dialog"),
            parsed_effects[0].methods[1].fn_ident
        );
    }

    #[test]
    fn parse_multiple_traits() {
        let parsed_files = read_rust_file_content(vec![
            "../tests/effect_crypto_file/mod.rs".to_string(),
            "../tests/effect_of_something_file/mod.rs".to_string(),
        ])
        .expect("expected test fixtures to load");

        let parsed_effects = parse_effects(&parsed_files).expect("every method marked");
        assert_eq!(2, parsed_effects.len());
        assert_eq!(
            PascalCaseIdent::from("AccountProvisioningEffects"),
            parsed_effects[0].trait_ident
        );
        assert_eq!(
            PascalCaseIdent::from("UiEffects"),
            parsed_effects[1].trait_ident
        );
        // `encrypt` is inline: called under the lock, not triggered.
        assert!(parsed_effects[0].inline);
        assert_eq!(2, parsed_effects[0].methods.len());
        assert_eq!(
            SnakeCaseIdent::from("get_or_create_async_key"),
            parsed_effects[0].methods[0].fn_ident
        );
    }

    // Scenario: the clock's `now_ms` returns a plain `i64`; it is marked
    // `inline`, so it parses – a capability a command may take, with no
    // triggered method.
    #[test]
    fn an_inline_method_parses_without_a_result() {
        let parsed_files = read_effect_files(vec!["amboss_capabilities::clock".to_string()])
            .expect("expected the bundled clock contract");

        let parsed_effects = parse_effects(&parsed_files).expect("every method marked");

        assert_eq!(1, parsed_effects.len());
        assert_eq!(
            PascalCaseIdent::from("ClockEffects"),
            parsed_effects[0].trait_ident
        );
        assert!(parsed_effects[0].inline);
        assert!(parsed_effects[0].methods.is_empty());
    }

    // Scenario: every method of every contract Amboss carries says what
    // kind of effect it is – a new method without a mark fails here, not
    // first in an app.
    #[test]
    fn every_bundled_contract_marks_every_method() {
        let all = crate::parsing::bundled_contracts::bundled_contract_paths();
        assert!(all.len() > 15, "the contracts are listed: {all:?}");
        for contract in all {
            let files = read_effect_files(vec![contract.to_string()]).expect("bundled");
            if let Err(error) = parse_effects(&files) {
                panic!("{contract}: {error}");
            }
        }
    }

    fn marked(source: &str) -> syn::Result<Vec<super::ParsedEffect>> {
        parse_effects(&[
            parse_rust_file_macro::parsing::read_rust_files::ParsedFile {
                base_path: syn::parse_quote!(crate::contracts),
                source_code: parse_rust_file_macro::parsing::read_rust_files::SourceCodeString(
                    source.to_string(),
                ),
            },
        ])
    }

    // Scenario: a capability's method without a mark is a compile error
    // naming the method and the marks there are.
    #[test]
    fn an_unmarked_effect_method_is_an_error() {
        let error = marked(
            "pub trait StoreEffects {
                #[effect(read)]
                fn offer(&self, product: String) -> Result<u8, StoreError>;
                fn purchase(&self, product: String) -> Result<u8, StoreError>;
            }",
        )
        .expect_err("purchase is unmarked")
        .to_string();
        assert!(
            error.contains("`StoreEffects::purchase` does not say what kind of effect it is"),
            "{error}"
        );
        assert!(error.contains("`#[effect(action)]`"), "{error}");
    }

    // Scenario: each kind declares what is its own: a read its timeout,
    // retries and pause; an action its id – one parameter or several – and
    // its timeout; a write and an inline method nothing. The id's places
    // among the parameters are kept for the dispatch.
    #[test]
    fn each_kind_declares_what_is_its_own() {
        use super::EffectKind;
        use std::time::Duration;
        let effects = marked(
            r#"pub trait OutsideEffects {
                #[effect(inline)]
                fn now(&self) -> i64;
                #[effect(read, timeout = "30 s", retries = 2, pause = "200 ms")]
                fn probe(&self, item: u64) -> Result<bool, OutsideError>;
                #[effect(write)]
                fn save(&self, item: u64, bytes: Vec<u8>) -> Result<(), OutsideError>;
                #[amboss_generator::effect(action, by_id = (peer, item), timeout = "10 min")]
                fn send(&self, peer: String, bytes: Vec<u8>, item: u64) -> Result<(), OutsideError>;
                #[effect(action)]
                fn ask(&self) -> Result<bool, OutsideError>;
            }"#,
        )
        .expect("well-formed marks");
        let outside = &effects[0];
        assert!(outside.inline);
        let kinds: Vec<(String, EffectKind)> = outside
            .methods
            .iter()
            .map(|method| (method.fn_ident.to_string(), method.mark.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("probe".to_string(), EffectKind::Read),
                ("save".to_string(), EffectKind::Write),
                ("send".to_string(), EffectKind::Action),
                ("ask".to_string(), EffectKind::Action),
            ]
        );
        let probe = &outside.methods[0].mark;
        assert_eq!(probe.timeout, Some(Duration::from_secs(30)));
        assert_eq!(
            (probe.retries, probe.pause),
            (2, Duration::from_millis(200))
        );
        let send = &outside.methods[2];
        assert_eq!(send.mark.timeout, Some(Duration::from_secs(600)));
        assert_eq!(send.by_id_places, [0, 2]);
        assert!(outside.methods[3].by_id_places.is_empty());
    }

    // Scenario: a mark declaring what its kind has not – retries on an
    // action, a timeout on a write, an id naming no parameter, an unknown
    // kind, a timeout on an async method – is a compile error.
    #[test]
    fn a_mark_declaring_what_its_kind_has_not_is_an_error() {
        for (mark, signature, says) in [
            (
                "action, retries = 2",
                "fn buy(&self) -> Result<(), E>",
                "`retries` is nothing an `action` effect declares",
            ),
            (
                "write, timeout = \"3 s\"",
                "fn save(&self) -> Result<(), E>",
                "`timeout` is nothing an `write` effect declares",
            ),
            (
                "action, by_id = product",
                "fn buy(&self, item: u8) -> Result<(), E>",
                "`by_id = product` names no parameter of `buy`",
            ),
            ("fast", "fn now(&self) -> i64", "no effect kind"),
            (
                "read, timeout = \"soon\"",
                "fn probe(&self) -> Result<(), E>",
                "a timeout is a number and",
            ),
            (
                "read, timeout = \"3 s\"",
                "async fn probe(&self) -> Result<(), E>",
                "`probe` is async",
            ),
        ] {
            let source = format!("pub trait OutsideEffects {{ #[effect({mark})] {signature}; }}");
            let error = marked(&source).expect_err(mark).to_string();
            assert!(error.contains(says), "{mark}: {error}");
        }
    }
}
