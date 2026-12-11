//! The shell functions' dispatcher: `ShellFnKind`, `call_shell_fn` and
//! `call_shell_fn_with` – a function's arguments read from a shell's bytes
//! (`ShellFnArgs_<Function>`), the function called, its value written
//! (`ShellFnResult_<Function>`). No app state, no lock: a shell function
//! is pure (`crate::shell_fn`).

use amboss_schema::{shell_fn_args_table, shell_fn_result_table};
use std::collections::BTreeMap;

use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::Ident;

use super::{Flat, flat_path, pascal_ident, unraw};
use crate::shell_fn::{ParamKind, ShellFn, Taken};

/// The dispatcher's items, for every app: one without shell functions has
/// an empty `ShellFnKind`, and its dispatcher answers every kind as no
/// function's – so a shell's bridge calls it whether the app has any.
/// `reader` holds the schema of what comes in, `writer` of what goes out.
pub(super) fn generate(
    reader: &Flat,
    writer: &Flat,
    shell_fns: &[ShellFn],
) -> syn::Result<TokenStream> {
    let variants: Vec<_> = shell_fns
        .iter()
        .map(|shell_fn| pascal_ident(&shell_fn.name))
        .collect();
    let names: Vec<String> = shell_fns
        .iter()
        .map(|shell_fn| unraw(&shell_fn.name))
        .collect();
    let count = shell_fns.len();
    let arms = shell_fns
        .iter()
        .zip(&variants)
        .map(|(shell_fn, variant)| {
            let body = arm(reader, writer, shell_fn)?;
            Ok(quote!(ShellFnKind::#variant => #body,))
        })
        .collect::<syn::Result<Vec<_>>>()?;
    // The capabilities the functions take, each once, by name: a
    // parameter of the dispatcher each – no lock is taken, the caller
    // lends what it holds.
    let capabilities: BTreeMap<String, Ident> = shell_fns
        .iter()
        .flat_map(ShellFn::capabilities)
        .map(|capability| {
            let trait_ident: Ident = capability.trait_ident.clone().into();
            (trait_ident.to_string(), trait_ident)
        })
        .collect();
    let traits: Vec<&Ident> = capabilities.values().collect();
    let generics: Vec<Ident> = traits
        .iter()
        .map(|trait_ident| format_ident!("{trait_ident}Capability"))
        .collect();
    let parameters: Vec<Ident> = traits
        .iter()
        .map(|trait_ident| capability_parameter(trait_ident))
        .collect();
    let capability_doc = if traits.is_empty() {
        String::new()
    } else {
        format!(
            " The capabilities ({}) are the ones the functions take by their inline methods: \
             lent by the caller, read under no lock of the runtime's.",
            traits
                .iter()
                .map(|trait_ident| format!("`{trait_ident}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let with_doc = format!(
        " Calls the shell function of the kind `kind` (`ShellFnKind as u16`) with the bytes of \
         its arguments – a `ShellFnArgs_<Function>`, none for a function without parameters – \
         and lends the bytes of its result, a `ShellFnResult_<Function>`, to `take`: they are \
         written with the thread's kept builder (`amboss_core::flat::write_lent`), so a call \
         allocates no buffer of its own. On the calling thread, without the runtime and without \
         a lock.{capability_doc}"
    );
    // An enum without variants takes no `repr` and has no value to cast;
    // its dispatcher uses neither the arguments nor `take`.
    let (repr, to_u16, unused) = if shell_fns.is_empty() {
        (
            quote!(),
            quote!(match self {}),
            quote!(let _ = (args, take);),
        )
    } else {
        (quote!(#[repr(u16)]), quote!(self as u16), quote!())
    };
    Ok(quote! {
        /// The app's shell functions (`#[amboss::shell_fn]`), by name: the
        /// kind a shell calls one by is its place here.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #repr
        pub enum ShellFnKind { #(#variants,)* }

        impl ShellFnKind {
            pub const ALL: [ShellFnKind; #count] = [#(ShellFnKind::#variants),*];

            /// The shell function a shell names by its `u16`.
            pub fn from_u16(kind: u16) -> ::core::option::Option<ShellFnKind> {
                ShellFnKind::ALL.get(usize::from(kind)).copied()
            }

            /// The `u16` a shell names the function by: its place in `ALL`.
            pub fn to_u16(self) -> u16 {
                #to_u16
            }

            /// The function's name.
            pub fn name(self) -> &'static str {
                match self { #(ShellFnKind::#variants => #names,)* }
            }
        }

        #[doc = #with_doc]
        ///
        /// # Errors
        /// `ProcessingError::Malformed`: no function is of the kind, or
        /// the bytes are no arguments of it;
        /// `ProcessingError::RefusedArgument`: an argument's validating
        /// function refused it, named `ShellFns::<function>.<parameter>`;
        /// `ProcessingError::ShellFnFailed`: the function returned `Err`.
        pub fn call_shell_fn_with<#(#generics: #traits,)* Taken>(
            kind: u16,
            args: &[u8],
            #(#parameters: &#generics,)*
            take: impl ::core::ops::FnOnce(&[u8]) -> Taken,
        ) -> ::core::result::Result<Taken, ProcessingError> {
            let function = ShellFnKind::from_u16(kind).ok_or_else(|| ProcessingError::Malformed {
                reason: ::std::format!("no shell function is of the kind {kind}"),
            })?;
            #unused
            match function {
                #(#arms)*
            }
        }

        /// [`call_shell_fn_with`], the bytes of the result as a `Vec`.
        ///
        /// # Errors
        /// As [`call_shell_fn_with`].
        pub fn call_shell_fn<#(#generics: #traits,)*>(
            kind: u16,
            args: &[u8],
            #(#parameters: &#generics,)*
        ) -> ::core::result::Result<::std::vec::Vec<u8>, ProcessingError> {
            call_shell_fn_with(kind, args, #(#parameters,)* <[u8]>::to_vec)
        }
    })
}

/// The dispatcher's parameter of the capability `trait_ident`:
/// `clock_effects` of `ClockEffects`.
fn capability_parameter(trait_ident: &Ident) -> Ident {
    format_ident!(
        "{}",
        SnakeCaseIdent::from(PascalCaseIdent::from(trait_ident.clone())).to_string()
    )
}

/// One function's arm: its arguments read, the function called – with the
/// capabilities it takes, as the dispatcher was lent them –, its value
/// written and lent.
fn arm(reader: &Flat, writer: &Flat, shell_fn: &ShellFn) -> syn::Result<TokenStream> {
    let flat = flat_path();
    let name = unraw(&shell_fn.name);
    let passed = shell_fn.passed();
    let read = if passed.is_empty() {
        quote! {
            if !args.is_empty() {
                return ::core::result::Result::Err(ProcessingError::Malformed {
                    reason: ::std::format!(
                        "the shell function `{}` takes no arguments, {} bytes came",
                        #name,
                        args.len()
                    ),
                });
            }
        }
    } else {
        quote! {
            let buffer = #flat::FlatBuffer::new(args);
            let table = buffer.root()?;
        }
    };
    let fields = if passed.is_empty() {
        &[]
    } else {
        reader.table_fields(&shell_fn_args_table(&shell_fn.name))?
    };
    let mut bindings = Vec::new();
    let mut call_args = Vec::new();
    for param in &shell_fn.params {
        match &param.kind {
            ParamKind::Passed { taken, .. } => {
                let local = reader.fresh("arg");
                let param_name = unraw(&param.ident);
                let place = format!("ShellFns::{name}.{param_name}");
                let value = match fields.iter().find(|field| field.name == param_name) {
                    Some(field) => {
                        let value = reader.read_field(field, &quote!(table), &place)?;
                        quote!(#flat::read_at(#place, || {
                            let value = #value;
                            ::core::result::Result::Ok(value)
                        })?)
                    }
                    None => quote!(::core::default::Default::default()),
                };
                // A lent string or slice is read as what owns it: the
                // function's `&str` or `&[T]` alone names no type to read.
                let (owner, lent) = match taken {
                    Taken::Owned => (quote!(), quote!(#local)),
                    Taken::Lent => (quote!(), quote!(&#local)),
                    Taken::LentStr => (quote!(: ::std::string::String), quote!(#local.as_str())),
                    Taken::LentSlice => (quote!(: ::std::vec::Vec<_>), quote!(#local.as_slice())),
                };
                bindings.push(quote!(let #local #owner = #value;));
                call_args.push(lent);
            }
            ParamKind::Capability(capability) => {
                let parameter = capability_parameter(&capability.trait_ident.clone().into());
                call_args.push(quote!(#parameter));
            }
        }
    }
    let module = &shell_fn.module;
    let function = &shell_fn.name;
    let failed = shell_fn.fallible.then(|| {
        quote! {
            let result = match result {
                ::core::result::Result::Ok(value) => value,
                ::core::result::Result::Err(error) => {
                    return ::core::result::Result::Err(ProcessingError::ShellFnFailed {
                        function: ::std::string::ToString::to_string(#name),
                        reason: ::std::string::ToString::to_string(&error),
                    });
                }
            };
        }
    });
    let result_fields = writer.table_fields(&shell_fn_result_table(&shell_fn.name))?;
    let value = writer.fresh("value");
    let values: Vec<TokenStream> = result_fields.iter().map(|_| quote!(#value)).collect();
    let written = writer.table(result_fields, &values)?;
    let bound = if result_fields.is_empty() {
        quote!(let _ = &result;)
    } else {
        quote!(let #value = &result;)
    };
    Ok(quote!({
        #read
        #(#bindings)*
        let result = #module::#function(#(#call_args),*);
        #failed
        #bound
        ::core::result::Result::Ok(#flat::write_lent(|fbb| #written, take))
    }))
}
