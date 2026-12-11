//! Shell functions: pure functions of the core a shell calls
//! synchronously – a page curl's frame, a pan's movement, a layout –, each
//! a `pub fn` marked `#[amboss::shell_fn]`.
//!
//! # The design
//!
//! A command changes a model and a view reads one; both go through the
//! runtime, asynchronously. A shell function touches neither: it is a
//! function of its arguments alone, so a shell calls it on its own thread,
//! without a runtime handle and without a lock, and has the value when the
//! call returns – also once per frame.
//!
//! - **The mark** stands on a `pub fn` in one of the core's model-free
//!   sub-crates (below). `generate_core_api` finds it when it scans the
//!   crate, as it finds a view.
//! - **The schema**: a function's parameters are the table
//!   `ShellFnArgs_<Function>` (a field per parameter; none for a function
//!   without parameters), its value the table
//!   `ShellFnResult_<Function> { value }`.
//! - **The dispatcher**: `ShellFnKind` (`#[repr(u16)]`, the functions by
//!   name) and `call_shell_fn(kind, args) -> Result<Vec<u8>,
//!   ProcessingError>`, which reads the arguments, calls the function and
//!   writes its value; `call_shell_fn_with(kind, args, take)` lends the
//!   value's bytes out of the thread's kept builder instead of making a
//!   `Vec` of them. A capability the app's shell functions take is one
//!   more parameter of both (`clock_effects: &impl ClockEffects`), in the
//!   capabilities' order by name: lent by the caller, no lock taken.
//! - **What fails**: bytes that are no arguments are
//!   `ProcessingError::Malformed`; an argument its type's validating
//!   function refuses (`#[amboss::validated(by = …)]`) is
//!   `ProcessingError::RefusedArgument`, named `ShellFns::<function>.
//!   <parameter>`; the `Err` of a function returning `Result<T, E>` is
//!   `ProcessingError::ShellFnFailed` with the error's text (`E: Display`).
//! - **The typed layers** (Dart, Swift, Kotlin, Rust) each write `ShellFns`:
//!   made once over the call – `(kind, bytes of the arguments) -> bytes of
//!   the result`, the transport's synchronous call –, with a plain typed
//!   function per shell function.
//!
//! # What a shell function is
//!
//! Pure: the same arguments give the same value, and nothing else happens.
//! The mark and the scan refuse what they can see:
//!
//! - a model or a model's field (`&Model`, `#[field]`): that is a view's;
//! - `&mut` anything, a receiver, `async`, `unsafe`, generic parameters;
//! - a capability – but for an inline view (`&impl InlineTextMeasure`, or a
//!   capability with `#[effect(inline)]` methods only), by the views' rule:
//!   a fast lookup, called on the shell's thread. With one, the function is
//!   as pure as the capability's answers are;
//! - a value that is no type of the schema (the schema refuses it), and
//!   `()`: a shell function returns its value;
//! - a body that names `static`, `thread_local`, `rand`, `SystemTime` or
//!   `Instant`. This is a **guard, not a proof**: it reads the function's
//!   own tokens and stops at the first call – what the functions it calls
//!   do, it does not see. Purity stays the author's promise.
//!
//! The mark stands only in a **model-free sub-crate** of the core
//! (`app_core/<sub_crate>/src/…`: a directory below the scanned crate with
//! a `src/` of its own and no `#[derive(amboss::Model)]` in it): what
//! holds no model cannot read one. In the core crate's own modules, or in
//! a sub-crate that holds a model, it is refused.
//!
//! Not for constants – the app's are its `#[amboss::shell_start]` function's,
//! handed with the open's answer (`crate::shell_start`) –, and not for what
//! a view can carry.
//!
//! A parameter may be borrowed – `&str`, `&[T]`, `&T`: the dispatcher reads
//! the owned value (`String`, `Vec<T>`, `T`) and lends it.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::scan_crate::{ScannedFile, derives, is_marked};
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{Error, FnArg, Ident, Item, ItemFn, Pat, Result, ReturnType, Type, Visibility};

use crate::generating::generate_cqrs_api::{
    CalledFrom, CapabilityArgumentDependency, LockAccess, capability_argument_refusal,
    detect_capability_dependency_type,
};
use crate::generating::generate_views::ViewCapabilities;

/// The mark, by its last segment.
const MARK: &str = "shell_fn";

/// What a shell function's body may not name: each reaches state outside
/// the arguments. A guard, not a proof – see the module's documentation.
const IMPURE: [&str; 5] = ["static", "thread_local", "rand", "SystemTime", "Instant"];

/// A shell function of the scanned crate.
#[derive(Debug, Clone)]
pub(crate) struct ShellFn {
    pub(crate) name: Ident,
    /// The module the generated code names it by (`geometry::curl`).
    pub(crate) module: syn::Path,
    pub(crate) params: Vec<ShellFnParam>,
    /// The value it returns: a `Result`'s `Ok`.
    pub(crate) returns: Type,
    /// Whether it returns a `Result`, whose `Err` fails the call.
    pub(crate) fallible: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ShellFnParam {
    pub(crate) ident: Ident,
    pub(crate) kind: ParamKind,
}

#[derive(Debug, Clone)]
pub(crate) enum ParamKind {
    /// The shell passes it: the owned type that crosses, and how the
    /// function takes it (`&str` crosses as `String` and is lent).
    Passed { tipe: Box<Type>, taken: Taken },
    /// An inline capability view, handed in by the dispatcher.
    Capability(CapabilityArgumentDependency),
}

/// How a function takes a parameter a shell passes: the dispatcher reads
/// the owned value and hands it on so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// By value.
    Owned,
    /// `&T`: the value, lent.
    Lent,
    /// `&str`: a `String`, lent.
    LentStr,
    /// `&[T]`: a `Vec<T>`, lent.
    LentSlice,
}

impl ShellFn {
    /// The parameters a shell passes, in their order, as the owned types
    /// that cross.
    pub(crate) fn passed(&self) -> Vec<(Ident, Type)> {
        self.params
            .iter()
            .filter_map(|param| match &param.kind {
                ParamKind::Passed { tipe, .. } => {
                    Some((param.ident.clone(), tipe.as_ref().clone()))
                }
                ParamKind::Capability(_) => None,
            })
            .collect()
    }

    /// The capabilities it takes.
    pub(crate) fn capabilities(&self) -> impl Iterator<Item = &CapabilityArgumentDependency> {
        self.params.iter().filter_map(|param| match &param.kind {
            ParamKind::Capability(capability) => Some(capability),
            ParamKind::Passed { .. } => None,
        })
    }
}

/// The mark itself: on a `pub fn` that takes no receiver, no `&mut`, no
/// generic parameters, is neither `async` nor `unsafe`, returns a value and
/// names nothing impure in its body. It changes nothing:
/// `generate_core_api` finds the function by it when it scans the crate.
pub fn shell_fn(args: TokenStream, item: TokenStream) -> TokenStream {
    let checked = if args.is_empty() {
        syn::parse2::<Item>(item.clone()).and_then(|item| match item {
            Item::Fn(function) => marked_function(&function),
            other => Err(Error::new_spanned(
                other,
                "`#[amboss::shell_fn]` marks a function: a pure function a shell calls \
                 synchronously",
            )),
        })
    } else {
        Err(Error::new_spanned(&args, "`shell_fn` takes nothing"))
    };
    match checked {
        Ok(()) => item,
        Err(error) => {
            let error = error.into_compile_error();
            quote::quote!(#item #error)
        }
    }
}

/// The words the refusals of a mark on a pure function use.
pub(crate) struct PureMark {
    /// What the function is called in a refusal: `shell function`.
    pub(crate) what: &'static str,
    /// Who calls it: `the generated dispatcher`.
    pub(crate) caller: &'static str,
}

/// The shell functions' mark.
const SHELL_FN: PureMark = PureMark {
    what: "shell function",
    caller: "the generated dispatcher",
};

/// What the mark sees of one function, without the app's models and
/// capabilities: its form and its body's tokens.
fn marked_function(function: &ItemFn) -> Result<()> {
    pure_function(function, &SHELL_FN)
}

/// The form of a pure function a mark stands on, and its body's tokens: a
/// `pub fn` that takes no receiver, no `&mut` and no generic parameters, is
/// neither `async` nor `unsafe`, returns a value and names nothing impure.
pub(crate) fn pure_function(function: &ItemFn, mark: &PureMark) -> Result<()> {
    let PureMark { what, caller } = mark;
    let name = &function.sig.ident;
    let refuse = |tokens: &dyn ToTokens, why: &str| {
        Err(Error::new_spanned(
            tokens,
            format!("the {what} `{name}` {why}"),
        ))
    };
    if !matches!(function.vis, Visibility::Public(_)) {
        return refuse(
            &function.sig,
            &format!("is not `pub`: {caller} calls it from the core crate"),
        );
    }
    if let Some(asyncness) = &function.sig.asyncness {
        return refuse(
            asyncness,
            &format!("is `async`: {caller} calls it synchronously"),
        );
    }
    if let Some(unsafety) = &function.sig.unsafety {
        return refuse(
            unsafety,
            &format!("is `unsafe`: a {what} is a pure function"),
        );
    }
    if !function.sig.generics.params.is_empty() {
        return refuse(
            &function.sig.generics,
            "takes generic parameters: what crosses is of the schema's types",
        );
    }
    for input in &function.sig.inputs {
        match input {
            FnArg::Receiver(receiver) => {
                return refuse(
                    receiver,
                    &format!("takes `self`: a {what} is a free function of its arguments"),
                );
            }
            FnArg::Typed(typed) => {
                if !matches!(&*typed.pat, Pat::Ident(pat) if pat.subpat.is_none()) {
                    return refuse(&typed.pat, "takes a pattern: name each parameter");
                }
                if let Type::Reference(reference) = &*typed.ty
                    && reference.mutability.is_some()
                {
                    return refuse(
                        &typed.ty,
                        "takes a `&mut`: a pure function changes nothing – take the value and \
                         return the new one",
                    );
                }
            }
        }
    }
    match &function.sig.output {
        ReturnType::Default => {
            return refuse(
                &function.sig,
                &format!("returns nothing: a {what} returns its value"),
            );
        }
        ReturnType::Type(_, tipe) if is_unit(tipe) => {
            return refuse(tipe, &format!("returns `()`: a {what} returns its value"));
        }
        ReturnType::Type(..) => {}
    }
    match impure_token(function.block.to_token_stream()) {
        Some(token) => Err(Error::new(
            token.span(),
            format!(
                "the {what} `{name}` names `{token}`: a {what} is pure – the same arguments give \
                 the same value, and it reaches no state outside them"
            ),
        )),
        None => Ok(()),
    }
}

fn is_unit(tipe: &Type) -> bool {
    matches!(tipe, Type::Tuple(tuple) if tuple.elems.is_empty())
}

/// The first token of the body that names something impure. The lifetime
/// `'static` is none.
pub(crate) fn impure_token(tokens: TokenStream) -> Option<Ident> {
    let mut after_tick = false;
    for token in tokens {
        match token {
            TokenTree::Group(group) => {
                if let Some(found) = impure_token(group.stream()) {
                    return Some(found);
                }
                after_tick = false;
            }
            TokenTree::Ident(ident) => {
                if !after_tick && IMPURE.iter().any(|impure| ident == impure) {
                    return Some(ident);
                }
                after_tick = false;
            }
            TokenTree::Punct(punct) => after_tick = punct.as_char() == '\'',
            TokenTree::Literal(_) => after_tick = false,
        }
    }
    None
}

/// The shell functions of the scanned crate, by name – the order of their
/// kinds. Refused: the mark outside a model-free sub-crate, a parameter
/// that is a model, a model's field or a capability other than an inline
/// view, and two functions of one name.
pub(crate) fn shell_fns_of(
    files: &[ScannedFile],
    models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
) -> Result<Vec<ShellFn>> {
    let mut refused: Option<Error> = None;
    let mut refuse = |error: Error| match &mut refused {
        Some(refused) => refused.combine(error),
        None => refused = Some(error),
    };
    let mut found: Vec<(ShellFn, &str)> = Vec::new();
    for file in files {
        for function in marked_in(file) {
            if let Some(why) = not_in_a_model_free_sub_crate(file, files, MARK) {
                refuse(Error::new(
                    Span::call_site(),
                    format!(
                        "the shell function `{}` in `{}`: {why}",
                        function.sig.ident, file.file
                    ),
                ));
                continue;
            }
            match read(function, &file.base_path, models, capabilities) {
                Ok(shell_fn) => found.push((shell_fn, file.file.as_str())),
                Err(error) => refuse(Error::new(
                    Span::call_site(),
                    format!(
                        "the shell function `{}` in `{}` {error}",
                        function.sig.ident, file.file
                    ),
                )),
            }
        }
    }
    found.sort_by(|(a, a_file), (b, b_file)| {
        (a.name.to_string(), *a_file).cmp(&(b.name.to_string(), *b_file))
    });
    for pair in found.windows(2) {
        if let [(first, first_file), (second, second_file)] = pair
            && first.name == second.name
        {
            refuse(Error::new(
                Span::call_site(),
                format!(
                    "two shell functions are named `{}`, in `{first_file}` and in \
                     `{second_file}`: a shell calls one by its name; rename one",
                    first.name
                ),
            ));
        }
    }
    match refused {
        Some(refused) => Err(refused),
        None => Ok(found.into_iter().map(|(shell_fn, _)| shell_fn).collect()),
    }
}

/// The functions of the file marked `#[shell_fn]` (by the mark's last
/// segment: `#[amboss::shell_fn]`).
fn marked_in(file: &ScannedFile) -> impl Iterator<Item = &ItemFn> {
    file.ast.items.iter().filter_map(|item| match item {
        Item::Fn(function) if is_marked(&function.attrs, MARK) => Some(function),
        _ => None,
    })
}

/// Why the file is none of a model-free sub-crate, for a function marked
/// `#[amboss::<mark>]`; `None` where it is one. A sub-crate's file is
/// reached by the sub-crate's name (`geometry::…`), the core crate's own by
/// `crate::…`; a sub-crate is model-free while no file of it derives
/// `Model`.
pub(crate) fn not_in_a_model_free_sub_crate(
    file: &ScannedFile,
    files: &[ScannedFile],
    mark: &str,
) -> Option<String> {
    let root = root_of(&file.base_path)?;
    if root == "crate" {
        return Some(format!(
            "`#[amboss::{mark}]` marks a function of a model-free sub-crate of the core \
             (`<core>/<sub_crate>/src/…`), not one of the core crate's own modules – what holds \
             no model cannot read one"
        ));
    }
    files
        .iter()
        .filter(|other| root_of(&other.base_path).as_ref() == Some(&root))
        .find_map(|other| {
            other.ast.items.iter().find_map(|item| match item {
                Item::Struct(item) if derives(&item.attrs, "Model") => {
                    Some((item.ident.to_string(), other.file.as_str()))
                }
                _ => None,
            })
        })
        .map(|(model, model_file)| {
            format!(
                "the sub-crate `{root}` holds the model `{model}` (`{model_file}`); \
                 `#[amboss::{mark}]` marks a function of a model-free sub-crate"
            )
        })
}

fn root_of(path: &syn::Path) -> Option<String> {
    path.segments
        .first()
        .map(|segment| segment.ident.to_string())
}

/// One marked function read with the app's models and capabilities: what
/// the mark could not tell. The error continues "the shell function `f` in
/// `file` …".
fn read(
    function: &ItemFn,
    module: &syn::Path,
    models: &[PascalCaseIdent],
    capabilities: &ViewCapabilities,
) -> std::result::Result<ShellFn, String> {
    // The form again: the scan also reads a function whose mark did not
    // run (a file not compiled), and names what the mark would.
    marked_function(function).map_err(|error| format!("is refused: {error}"))?;
    let mut params = Vec::new();
    for input in &function.sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err("takes `self`".to_string());
        };
        let Pat::Ident(pat) = &*typed.pat else {
            return Err("takes a pattern: name each parameter".to_string());
        };
        let ident = pat.ident.clone();
        if typed.attrs.iter().any(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|s| s.ident == "field")
        }) {
            return Err(format!(
                "takes `{ident}` as a model's field (`#[field]`): a shell function reads no \
                 model – that is a view"
            ));
        }
        if let Some(model) = model_named(&typed.ty, models) {
            return Err(format!(
                "takes the model `{model}` (`{ident}`): a shell function reads no model – that \
                 is a view"
            ));
        }
        if let Some(capability) = detect_capability_dependency_type(&typed.ty, capabilities.all) {
            if capability.access == LockAccess::Write {
                return Err(format!(
                    "takes the capability `{}` as `&mut`: a shell function only reads",
                    capability.trait_ident
                ));
            }
            if let Some(refusal) = capability_argument_refusal(
                &capability,
                capabilities.kinds_of(&capability.trait_ident),
                CalledFrom::Frame,
            ) {
                return Err(format!("takes `{ident}`: {refusal}"));
            }
            params.push(ShellFnParam {
                ident,
                kind: ParamKind::Capability(capability),
            });
            continue;
        }
        if contains_impl_or_dyn(&typed.ty) {
            return Err(format!(
                "takes `{ident}: {}`: no capability of the app with an `#[effect(inline)]` \
                 method, and no value a shell passes",
                typed.ty.to_token_stream()
            ));
        }
        let (tipe, taken) = owned(&typed.ty);
        params.push(ShellFnParam {
            ident,
            kind: ParamKind::Passed {
                tipe: Box::new(tipe),
                taken,
            },
        });
    }
    let ReturnType::Type(_, output) = &function.sig.output else {
        return Err("returns nothing: a shell function returns its value".to_string());
    };
    let (returns, fallible) = match result_ok(output) {
        Some(ok) => (ok, true),
        None => ((**output).clone(), false),
    };
    Ok(ShellFn {
        name: function.sig.ident.clone(),
        module: module.clone(),
        params,
        returns,
        fallible,
    })
}

/// The model a parameter's type names, behind any reference.
fn model_named(tipe: &Type, models: &[PascalCaseIdent]) -> Option<String> {
    match tipe {
        Type::Reference(reference) => model_named(&reference.elem, models),
        Type::Paren(paren) => model_named(&paren.elem, models),
        Type::Group(group) => model_named(&group.elem, models),
        Type::Path(path) => {
            let name = path.path.segments.last()?.ident.to_string();
            models
                .iter()
                .any(|model| model.to_string() == name)
                .then_some(name)
        }
        _ => None,
    }
}

fn contains_impl_or_dyn(tipe: &Type) -> bool {
    match tipe {
        Type::ImplTrait(_) | Type::TraitObject(_) => true,
        Type::Reference(reference) => contains_impl_or_dyn(&reference.elem),
        Type::Paren(paren) => contains_impl_or_dyn(&paren.elem),
        Type::Group(group) => contains_impl_or_dyn(&group.elem),
        _ => false,
    }
}

/// The owned type a parameter crosses as, and how the function takes it:
/// `&str` is a `String`, `&[T]` a `Vec<T>`, `&T` a `T`.
fn owned(tipe: &Type) -> (Type, Taken) {
    match tipe {
        Type::Reference(reference) => match &*reference.elem {
            Type::Path(path) if path.path.is_ident("str") => {
                (syn::parse_quote!(String), Taken::LentStr)
            }
            Type::Slice(slice) => {
                let element = &slice.elem;
                (syn::parse_quote!(Vec<#element>), Taken::LentSlice)
            }
            other => (other.clone(), Taken::Lent),
        },
        Type::Paren(paren) => owned(&paren.elem),
        Type::Group(group) => owned(&group.elem),
        other => (other.clone(), Taken::Owned),
    }
}

/// The `Ok` of a `Result<T, E>`, by the type's last segment.
pub(crate) fn result_ok(tipe: &Type) -> Option<Type> {
    let Type::Path(path) = tipe else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != "Result" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return None;
    };
    match arguments.args.first()? {
        syn::GenericArgument::Type(ok) => Some(ok.clone()),
        _ => None,
    }
}

/// The schema's roots of the scanned crate's shell functions, in the order
/// of their kinds, for the codegen step – which reads the crate without
/// its capabilities and refuses nothing: the crate's build does. What a
/// function takes as `&impl Trait` is a capability's view and crosses not.
pub(crate) fn schema_roots_of(files: &[ScannedFile]) -> Vec<amboss_schema::ShellFnRoot> {
    let mut found: Vec<(amboss_schema::ShellFnRoot, &str)> = files
        .iter()
        .flat_map(|file| marked_in(file).map(move |function| (function, file.file.as_str())))
        .filter_map(|(function, file)| {
            let ReturnType::Type(_, output) = &function.sig.output else {
                return None;
            };
            let params = function
                .sig
                .inputs
                .iter()
                .filter_map(|input| match input {
                    FnArg::Typed(typed) if !contains_impl_or_dyn(&typed.ty) => match &*typed.pat {
                        Pat::Ident(pat) => Some((pat.ident.clone(), owned(&typed.ty).0)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            Some((
                amboss_schema::ShellFnRoot {
                    name: function.sig.ident.clone(),
                    params: Some(params),
                    returns: Some(result_ok(output).unwrap_or_else(|| (**output).clone())),
                },
                file,
            ))
        })
        .collect();
    found.sort_by(|(a, a_file), (b, b_file)| {
        (a.name.to_string(), *a_file).cmp(&(b.name.to_string(), *b_file))
    });
    found.into_iter().map(|(root, _)| root).collect()
}

/// The schema's roots of the shell functions, in the order of their kinds.
pub(crate) fn roots_of(shell_fns: &[ShellFn]) -> Vec<amboss_schema::ShellFnRoot> {
    shell_fns
        .iter()
        .map(|shell_fn| amboss_schema::ShellFnRoot {
            name: shell_fn.name.clone(),
            params: Some(shell_fn.passed()),
            returns: Some(shell_fn.returns.clone()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanned(file: &str, module: &str, source: &str) -> ScannedFile {
        ScannedFile {
            file: file.to_string(),
            path: std::path::PathBuf::new(),
            base_path: syn::parse_str(module).expect("the module path parses"),
            source: source.to_string(),
            ast: syn::parse_file(source).expect("the source parses"),
        }
    }

    fn no_capabilities() -> ViewCapabilities<'static> {
        ViewCapabilities {
            all: &[],
            inline: &[],
            only_inline: &[],
            read: &[],
            only_inline_or_read: &[],
        }
    }

    fn refusal(source: &str) -> String {
        let item: TokenStream = source.parse().expect("the source parses");
        let out = shell_fn(TokenStream::new(), item).to_string();
        match out.find("compile_error") {
            Some(at) => out[at..].to_string(),
            None => String::new(),
        }
    }

    // Scenario: the functions marked in a model-free sub-crate are the
    // app's shell functions, by name; a borrowed parameter crosses as its
    // owned type and is lent, a `Result`'s `Ok` is the value.
    #[test]
    fn the_marked_functions_of_a_sub_crate_are_the_shell_functions() {
        let files = [
            scanned(
                "geometry/src/lib.rs",
                "geometry",
                "#[amboss::shell_fn] pub fn scaled(point: Point, by: f64) -> Point { point }
                 #[shell_fn] pub fn named(name: &str, tags: &[Tag], at: &Point) -> Result<Label, Refused> { todo() }
                 pub fn plain(a: u8) -> u8 { a }",
            ),
            scanned(
                "src/domain/shelf_model.rs",
                "crate::domain::shelf_model",
                "#[derive(amboss::Model)] pub struct ShelfModel { #[persist] books: Vec<String> }",
            ),
        ];
        let models = [PascalCaseIdent::from("ShelfModel")];
        let found = shell_fns_of(&files, &models, &no_capabilities()).expect("two functions");
        let names: Vec<String> = found.iter().map(|f| f.name.to_string()).collect();
        assert_eq!(names, ["named", "scaled"]);
        let named = &found[0];
        assert!(named.fallible);
        assert_eq!(named.returns, syn::parse_quote!(Label));
        let passed: Vec<String> = named
            .passed()
            .iter()
            .map(|(ident, tipe)| format!("{ident}: {}", tipe.to_token_stream()))
            .collect();
        assert_eq!(passed, ["name: String", "tags: Vec < Tag >", "at: Point"]);
        let taken: Vec<Taken> = named
            .params
            .iter()
            .filter_map(|param| match param.kind {
                ParamKind::Passed { taken, .. } => Some(taken),
                ParamKind::Capability(_) => None,
            })
            .collect();
        assert_eq!(taken, [Taken::LentStr, Taken::LentSlice, Taken::Lent]);
        assert!(!found[1].fallible);
        assert_eq!(found[1].module.to_token_stream().to_string(), "geometry");
    }

    // Scenario: the mark in the core crate's own module is refused, and so
    // is the mark in a sub-crate that holds a model.
    #[test]
    fn the_mark_outside_a_model_free_sub_crate_is_refused() {
        let in_core = [scanned(
            "src/domain/curl.rs",
            "crate::domain::curl",
            "#[amboss::shell_fn] pub fn twice(a: u8) -> u8 { a }",
        )];
        let refused = shell_fns_of(&in_core, &[], &no_capabilities()).expect_err("in the core");
        assert_eq!(
            refused.to_string(),
            "the shell function `twice` in `src/domain/curl.rs`: `#[amboss::shell_fn]` marks a \
             function of a model-free sub-crate of the core (`<core>/<sub_crate>/src/…`), not \
             one of the core crate's own modules – what holds no model cannot read one"
        );

        let with_model = [
            scanned(
                "pages/src/curl.rs",
                "pages::curl",
                "#[amboss::shell_fn] pub fn twice(a: u8) -> u8 { a }",
            ),
            scanned(
                "pages/src/model.rs",
                "pages::model",
                "#[derive(Model)] pub struct PagesModel { #[persist] count: u8 }",
            ),
        ];
        let refused =
            shell_fns_of(&with_model, &[], &no_capabilities()).expect_err("beside a model");
        assert_eq!(
            refused.to_string(),
            "the shell function `twice` in `pages/src/curl.rs`: the sub-crate `pages` holds the \
             model `PagesModel` (`pages/src/model.rs`); `#[amboss::shell_fn]` marks a function \
             of a model-free sub-crate"
        );
    }

    // Scenario: a shell function takes no model, no model's field and no
    // capability that is no inline view; an inline view it may take. Two
    // functions of one name are refused.
    #[test]
    fn a_shell_function_reads_no_model_and_only_an_inline_capability() {
        let models = [PascalCaseIdent::from("ShelfModel")];
        let all = [
            PascalCaseIdent::from("ClockEffects"),
            PascalCaseIdent::from("HotspotEffects"),
        ];
        let inline = [PascalCaseIdent::from("ClockEffects")];
        let capabilities = ViewCapabilities {
            all: &all,
            inline: &inline,
            only_inline: &inline,
            read: &[],
            only_inline_or_read: &inline,
        };
        let refused = |source: &str| {
            shell_fns_of(
                &[scanned("geometry/src/lib.rs", "geometry", source)],
                &models,
                &capabilities,
            )
            .expect_err("refused")
            .to_string()
        };
        assert!(
            refused("#[shell_fn] pub fn count(shelf: &ShelfModel) -> u8 { 0 }").contains(
                "takes the model `ShelfModel` (`shelf`): a shell function reads no model"
            )
        );
        assert!(
            refused("#[shell_fn] pub fn count(#[field(ShelfModel.books)] books: &Vec<String>) -> u8 { 0 }")
                .contains("takes `books` as a model's field (`#[field]`)")
        );
        assert!(
            refused("#[shell_fn] pub fn joined(hotspot: &impl HotspotEffects) -> u8 { 0 }")
                .contains("`HotspotEffects` has no `#[effect(inline)]` method")
        );
        assert!(
            refused("#[shell_fn] pub fn shown(shown: &impl Display) -> u8 { 0 }")
                .contains("no capability of the app with an `#[effect(inline)]` method")
        );
        assert!(
            refused(
                "#[shell_fn] pub fn twice(a: u8) -> u8 { a }
                 mod more { }
                 #[shell_fn] pub fn twice(a: u16) -> u16 { a }"
            )
            .contains("two shell functions are named `twice`")
        );

        let taken = shell_fns_of(
            &[scanned(
                "geometry/src/lib.rs",
                "geometry",
                "#[shell_fn] pub fn aged(born: u64, clock: &impl ClockEffects) -> u64 { born }",
            )],
            &models,
            &capabilities,
        )
        .expect("an inline capability is taken");
        assert_eq!(taken[0].capabilities().count(), 1);
        assert_eq!(taken[0].passed().len(), 1);
    }

    // Scenario: the mark stands on a `pub fn` of its arguments that
    // returns a value; anything else is refused where it stands.
    #[test]
    fn the_mark_refuses_what_is_no_pure_function() {
        assert_eq!(refusal("pub fn twice(a: u8) -> u8 { a + a }"), "");
        assert_eq!(
            refusal("pub fn named(name: &'static str) -> u8 { 0 }"),
            "",
            "the lifetime `'static` is no `static`"
        );
        let refused = |source: &str, why: &str| {
            let refusal = refusal(source);
            assert!(refusal.contains(why), "`{source}`: {refusal}");
        };
        refused("pub struct Point { pub x: f64 }", "marks a function");
        refused("fn twice(a: u8) -> u8 { a }", "is not `pub`");
        refused("pub async fn twice(a: u8) -> u8 { a }", "is `async`");
        refused("pub unsafe fn twice(a: u8) -> u8 { a }", "is `unsafe`");
        refused(
            "pub fn twice<T>(a: T) -> u8 { 0 }",
            "takes generic parameters",
        );
        refused(
            "pub fn push(to: &mut Vec<u8>) -> u8 { 0 }",
            "takes a `&mut`",
        );
        refused("pub fn done(a: u8) { }", "returns nothing");
        refused("pub fn done(a: u8) -> () { }", "returns `()`");
        refused(
            "pub fn next() -> u64 { static NEXT: AtomicU64 = AtomicU64::new(0); 0 }",
            "names `static`",
        );
        refused(
            "pub fn now() -> u64 { if true { std::time::SystemTime::now(); } 0 }",
            "names `SystemTime`",
        );
        refused("pub fn roll() -> u8 { rand::random() }", "names `rand`");
        refused(
            "pub fn kept() -> u8 { thread_local! { } 0 }",
            "names `thread_local`",
        );
        refused(
            "pub fn since() -> u8 { Instant::now(); 0 }",
            "names `Instant`",
        );
        let item: TokenStream = "pub fn twice(a: u8) -> u8 { a }".parse().expect("parses");
        assert!(
            shell_fn(quote::quote!(sync), item)
                .to_string()
                .contains("`shell_fn` takes nothing")
        );
    }
}
