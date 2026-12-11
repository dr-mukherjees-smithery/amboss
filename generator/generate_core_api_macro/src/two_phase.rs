//! Two-phase commands: one command function, split at its `commit!` into
//! a computing phase that only reads the model (run under the read lock,
//! views keep reading) and a writing phase (run under the write lock).
//!
//! Two halves work together:
//! - the attribute `#[amboss_generator::two_phase]` rewrites the function
//!   where it is written ([`two_phase_impl`]): `&mut self` becomes `&self`,
//!   the code below `commit!` becomes a `move` closure over `this: &mut
//!   Self` – the compiler, not the generator, finds the values that cross
//!   the marker and their types –, and the function returns that closure
//!   as an `amboss_core::Prepared`;
//! - `generate_core_api`, reading the model's file as written, finds the
//!   marked commands ([`two_phase_commands`]) and generates their dispatch:
//!   read lock, the call, write lock, the commit – for `commit!()` only
//!   when the models' revisions are unchanged since the call.
//!
//! The generator cannot do the rewrite itself: it reads the domain files,
//! the compiler compiles them as they are.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use quote::{ToTokens, quote};

/// When the writing phase of a two-phase command runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitMode {
    /// `commit!()`: only when no model the command reads was written since
    /// its computing phase read it; else the command runs again.
    Checked,
    /// `commit!(always)`: whatever was written meanwhile – the writing
    /// phase checks what it needs itself.
    Always,
}

/// A command marked `#[two_phase]`, as the generator found it.
#[derive(Debug, Clone, PartialEq)]
pub struct TwoPhaseCommand {
    pub model: PascalCaseIdent,
    pub command: Ident,
    pub mode: CommitMode,
}

const MARKER: &str = "commit";
const ATTRIBUTE: &str = "two_phase";

fn is_named(path: &syn::Path, name: &str) -> bool {
    path.segments
        .last()
        .is_some_and(|segment| segment.ident == name)
}

/// The mode a `commit!` marker names: `commit!()` or `commit!(always)`.
fn commit_mode(mac: &syn::Macro) -> syn::Result<CommitMode> {
    let tokens = mac.tokens.to_string();
    match tokens.trim() {
        "" => Ok(CommitMode::Checked),
        "always" => Ok(CommitMode::Always),
        _ => Err(syn::Error::new_spanned(
            mac,
            "`commit!` takes nothing – `commit!()`: written only if the models are unchanged since the computation – or `always` – `commit!(always)`: written whatever changed",
        )),
    }
}

/// The place of the `commit!` statement in the body, and its mode. Exactly
/// one, at the top level of the body.
fn marker(block: &syn::Block, function: &Ident) -> syn::Result<(usize, CommitMode)> {
    let markers = block
        .stmts
        .iter()
        .enumerate()
        .filter_map(|(place, stmt)| match stmt {
            syn::Stmt::Macro(stmt) if is_named(&stmt.mac.path, MARKER) => Some((place, &stmt.mac)),
            syn::Stmt::Expr(syn::Expr::Macro(expr), _) if is_named(&expr.mac.path, MARKER) => {
                Some((place, &expr.mac))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    match markers.as_slice() {
        [(place, mac)] => Ok((*place, commit_mode(mac)?)),
        [] => Err(syn::Error::new_spanned(
            function,
            format!(
                "`#[two_phase]` command `{function}` has no `commit!()` at the top level of its body: the marker splits the computation (above it, reading only) from the writing (below it)"
            ),
        )),
        [_, (_, second), ..] => Err(syn::Error::new_spanned(
            second,
            format!("`{function}` has more than one `commit!`: a two-phase command splits once"),
        )),
    }
}

/// The commands of `model` marked `#[two_phase]`, each with its mode. A
/// marked query (`&self`), a marked command writing another model (`&mut
/// OtherModel`: only the command's own model is written, under its write
/// lock) and a body without one top-level `commit!` are compile errors.
pub fn two_phase_commands(
    model: &PascalCaseIdent,
    ast: &syn::File,
    models: &[PascalCaseIdent],
) -> syn::Result<Vec<TwoPhaseCommand>> {
    ast.items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item_impl) => Some(&item_impl.items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item {
            syn::ImplItem::Fn(function)
                if function
                    .attrs
                    .iter()
                    .any(|attr| is_named(attr.path(), ATTRIBUTE)) =>
            {
                Some(function)
            }
            _ => None,
        })
        .map(|function| {
            let name = &function.sig.ident;
            if !takes_mut_self(&function.sig) {
                return Err(syn::Error::new_spanned(
                    name,
                    format!("`#[two_phase]` is for a command (`&mut self`); `{name}` only reads"),
                ));
            }
            if let Some(other) = function.sig.inputs.iter().find_map(|input| match input {
                syn::FnArg::Typed(typed) => match &*typed.ty {
                    syn::Type::Reference(reference) if reference.mutability.is_some() => {
                        type_name(&reference.elem).filter(|name| {
                            models.iter().any(|model| model.to_string() == *name)
                        })
                    }
                    _ => None,
                },
                syn::FnArg::Receiver(_) => None,
            }) {
                return Err(syn::Error::new_spanned(
                    name,
                    format!(
                        "`#[two_phase]` command `{name}` writes `{other}` too: a two-phase command writes its own model only – take `&{other}` to read it"
                    ),
                ));
            }
            if let Some(field) = function.sig.inputs.iter().find_map(|input| match input {
                syn::FnArg::Typed(typed)
                    if typed
                        .attrs
                        .iter()
                        .any(crate::parsing::field_params::is_field_mark) =>
                {
                    Some(&typed.pat)
                }
                _ => None,
            }) {
                return Err(syn::Error::new_spanned(
                    field,
                    format!(
                        "`#[two_phase]` command `{name}` takes `#[field]` parameters: a two-phase command borrows its model whole, `&mut self` – its writing phase is given the model"
                    ),
                ));
            }
            let (_, mode) = marker(&function.block, name)?;
            Ok(TwoPhaseCommand {
                model: model.clone(),
                command: name.clone(),
                mode,
            })
        })
        .collect()
}

fn takes_mut_self(sig: &syn::Signature) -> bool {
    matches!(
        sig.inputs.first(),
        Some(syn::FnArg::Receiver(receiver))
            if receiver.reference.is_some() && receiver.mutability.is_some()
    )
}

fn type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// The lifetime of a two-phase command's reference arguments, which its
/// writing phase may hold.
const LIFETIME: &str = "'prepared";

/// `#[two_phase]` on a command: rewritten into its computing phase, which
/// returns its writing phase.
///
/// ```ignore
/// #[two_phase]
/// pub fn take(&mut self, bytes: Vec<u8>) -> Result<EventOutcome, E> {
///     let hash = heavy(&bytes);          // reads only
///     commit!(always);
///     self.store(hash);                  // writes
///     Ok(EventOutcome::no_further_follow_ups())
/// }
/// // becomes
/// pub fn take<'prepared>(&self, bytes: Vec<u8>)
///     -> Result<amboss_core::Prepared<'prepared, Self, EventOutcome, E>, E> {
///     let hash = heavy(&bytes);
///     Ok(amboss_core::Prepared::new(move |this: &mut Self| -> Result<EventOutcome, E> {
///         this.store(hash);
///         Ok(EventOutcome::no_further_follow_ups())
///     }))
/// }
/// ```
pub fn two_phase_impl(args: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !args.is_empty() {
        return Err(syn::Error::new_spanned(
            args,
            "`#[two_phase]` takes nothing; the mode is `commit!()` or `commit!(always)`",
        ));
    }
    let mut function: syn::ImplItemFn = syn::parse2(item)?;
    let name = function.sig.ident.clone();
    if !takes_mut_self(&function.sig) {
        return Err(syn::Error::new_spanned(
            &function.sig,
            format!("`#[two_phase]` is for a command (`&mut self`); `{name}` only reads"),
        ));
    }
    let (place, _) = marker(&function.block, &name)?;
    let (ok, error) = result_types(&function.sig.output).ok_or_else(|| {
        syn::Error::new_spanned(
            &function.sig.output,
            "a `#[two_phase]` command returns `Result<EventOutcome, ItsError>`",
        )
    })?;

    let lifetime = syn::Lifetime::new(LIFETIME, Span::call_site());
    function.sig.generics.params.insert(
        0,
        syn::GenericParam::Lifetime(syn::LifetimeParam::new(lifetime.clone())),
    );
    function
        .sig
        .inputs
        .iter_mut()
        .for_each(|input| match input {
            syn::FnArg::Receiver(receiver) => {
                receiver.mutability = None;
                *receiver.ty = syn::parse_quote!(&Self);
            }
            syn::FnArg::Typed(typed) => {
                if let syn::Type::Reference(reference) = &mut *typed.ty
                    && reference.lifetime.is_none()
                {
                    reference.lifetime = Some(lifetime.clone());
                }
            }
        });
    function.sig.output = syn::parse_quote! {
        -> ::std::result::Result<::amboss_core::Prepared<#lifetime, Self, #ok, #error>, #error>
    };

    let stmts = std::mem::take(&mut function.block.stmts);
    let (computing, writing) = stmts.split_at(place);
    let writing = &writing[1..];
    if writing.is_empty() {
        return Err(syn::Error::new_spanned(
            &name,
            format!(
                "`{name}` has nothing below its `commit!`: the writing phase ends with the command's result"
            ),
        ));
    }
    let writing = writing
        .iter()
        .map(|stmt| self_as_this(stmt.to_token_stream()))
        .collect::<TokenStream>();
    function.block = syn::parse_quote! {{
        #(#computing)*
        ::std::result::Result::Ok(::amboss_core::Prepared::new(
            move |this: &mut Self| -> ::std::result::Result<#ok, #error> { #writing },
        ))
    }};
    Ok(function.into_token_stream())
}

/// `T` and `E` of a `-> Result<T, E>`.
fn result_types(output: &syn::ReturnType) -> Option<(syn::Type, syn::Type)> {
    let syn::ReturnType::Type(_, ty) = output else {
        return None;
    };
    let syn::Type::Path(path) = &**ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != "Result" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return None;
    };
    let mut types = arguments.args.iter().filter_map(|argument| match argument {
        syn::GenericArgument::Type(ty) => Some(ty.clone()),
        _ => None,
    });
    Some((types.next()?, types.next()?))
}

/// `self` – the receiver – as `this`, the writing phase's model, in the
/// code below the marker, macros' arguments included. `self::` (a module
/// path) stays.
fn self_as_this(tokens: TokenStream) -> TokenStream {
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    tokens
        .iter()
        .enumerate()
        .map(|(place, token)| match token {
            TokenTree::Ident(ident) if ident == "self" && !starts_path(&tokens[place + 1..]) => {
                TokenTree::Ident(Ident::new("this", ident.span()))
            }
            TokenTree::Group(group) => {
                let mut renamed = Group::new(group.delimiter(), self_as_this(group.stream()));
                renamed.set_span(group.span());
                TokenTree::Group(renamed)
            }
            other => other.clone(),
        })
        .collect()
}

fn starts_path(rest: &[TokenTree]) -> bool {
    matches!(
        rest,
        [TokenTree::Punct(first), TokenTree::Punct(second), ..]
            if first.as_char() == ':' && second.as_char() == ':'
    )
}

/// `commit!` outside a `#[two_phase]` command – where the attribute did
/// not take it out – is a compile error.
pub fn commit_outside() -> TokenStream {
    quote! {
        ::std::compile_error!("`commit!` marks where a `#[amboss_generator::two_phase]` command stops computing and starts writing – on such a command's body, at its top level")
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
    use quote::quote;

    use super::{CommitMode, two_phase_commands, two_phase_impl};

    fn rewritten(item: proc_macro2::TokenStream) -> String {
        two_phase_impl(quote!(), item)
            .expect("rewritten")
            .to_string()
    }

    // Scenario: a two-phase command as written – reading above `commit!`,
    // writing below – becomes its computing phase: `&self`, the reference
    // arguments on `'prepared`, the code below the marker a `move` closure
    // over `this`, returned as `amboss_core::Prepared`.
    #[test]
    fn a_two_phase_command_is_rewritten_into_its_computing_phase() {
        let generated = rewritten(quote! {
            /// Takes the bytes.
            pub fn take(&mut self, bytes: Vec<u8>, clock: &impl ClockEffects) -> Result<EventOutcome, E> {
                let hash = heavy(&bytes, self.seed);
                commit!(always);
                self.store(hash, clock.now_ms());
                Ok(EventOutcome::no_further_follow_ups())
            }
        });
        let expected = quote! {
            /// Takes the bytes.
            pub fn take<'prepared>(&self, bytes: Vec<u8>, clock: &'prepared impl ClockEffects)
                -> ::std::result::Result<::amboss_core::Prepared<'prepared, Self, EventOutcome, E>, E> {
                let hash = heavy(&bytes, self.seed);
                ::std::result::Result::Ok(::amboss_core::Prepared::new(
                    move |this: &mut Self| -> ::std::result::Result<EventOutcome, E> {
                        this.store(hash, clock.now_ms());
                        Ok(EventOutcome::no_further_follow_ups())
                    },
                ))
            }
        };
        assert_eq!(generated, expected.to_string());
    }

    // Scenario: below the marker every `self` is the writing phase's model
    // – in a nested closure and in a macro's arguments too –, a module path
    // `self::` is not.
    #[test]
    fn below_the_marker_self_is_this() {
        let generated = rewritten(quote! {
            fn put(&mut self) -> Result<EventOutcome, E> {
                commit!();
                log::info!("{}", self.name);
                self.items.retain(|item| self::keep(item, &self.rule));
                Ok(self.done())
            }
        });
        assert!(
            generated.contains(
                &quote!(log::info!("{}", this.name); this.items.retain(|item| self::keep(item, &this.rule)); Ok(this.done()))
                    .to_string()
            ),
            "{generated}"
        );
    }

    // Scenario: what the rewrite refuses, each with an error saying why.
    #[test]
    fn a_malformed_two_phase_command_is_refused() {
        for (item, says) in [
            (
                quote!(
                    fn f(&mut self) -> Result<O, E> {
                        Ok(o)
                    }
                ),
                "has no `commit!()`",
            ),
            (
                quote!(
                    fn f(&mut self) -> Result<O, E> {
                        commit!();
                        commit!();
                        Ok(o)
                    }
                ),
                "more than one `commit!`",
            ),
            (
                quote!(
                    fn f(&mut self) -> Result<O, E> {
                        commit!(later);
                        Ok(o)
                    }
                ),
                "`commit!` takes",
            ),
            (
                quote!(
                    fn f(&self) -> Result<O, E> {
                        commit!();
                        Ok(o)
                    }
                ),
                "only reads",
            ),
            (
                quote!(
                    fn f(&mut self) -> Result<O, E> {
                        let a = 1;
                        commit!();
                    }
                ),
                "nothing below",
            ),
            (
                quote!(
                    fn f(&mut self) -> O {
                        commit!();
                        o
                    }
                ),
                "returns `Result",
            ),
        ] {
            let refused = two_phase_impl(quote!(), item).expect_err("refused");
            assert!(refused.to_string().contains(says), "{refused}");
        }
        let refused = two_phase_impl(
            quote!(fast),
            quote!(
                fn f(&mut self) {}
            ),
        )
        .expect_err("refused");
        assert!(refused.to_string().contains("takes nothing"), "{refused}");
    }

    // Scenario: the generator finds the marked commands of a model with
    // their modes; one writing another model is refused, one reading it is
    // fine.
    #[test]
    fn the_generator_finds_the_two_phase_commands() {
        let model = PascalCaseIdent::from("MediaModel");
        let models = [model.clone(), PascalCaseIdent::from("SettingsModel")];
        let ast: syn::File = syn::parse_quote! {
            impl MediaModel {
                #[amboss_generator::two_phase]
                pub fn take(&mut self, settings: &SettingsModel) -> Result<O, E> { commit!(always); Ok(o) }
                #[two_phase]
                pub fn add(&mut self, by: u32) -> Result<O, E> { let a = 1; commit!(); Ok(o) }
                pub fn plain(&mut self) -> Result<O, E> { Ok(o) }
            }
        };
        let found = two_phase_commands(&model, &ast, &models).expect("well-formed");
        assert_eq!(
            found
                .iter()
                .map(|command| (command.command.to_string(), command.mode))
                .collect::<Vec<_>>(),
            [
                ("take".to_string(), CommitMode::Always),
                ("add".to_string(), CommitMode::Checked)
            ]
        );
        let writes_other: syn::File = syn::parse_quote! {
            impl MediaModel {
                #[two_phase]
                pub fn take(&mut self, settings: &mut SettingsModel) -> Result<O, E> { commit!(); Ok(o) }
            }
        };
        let refused = two_phase_commands(&model, &writes_other, &models).expect_err("refused");
        assert!(
            refused.to_string().contains("writes `SettingsModel` too"),
            "{refused}"
        );
    }
}
