//! The Rust writer and reader of what crosses to the shells as
//! FlatBuffers, from the schema's mapping (`amboss_schema`): the bytes the
//! writers write are the `.fbs`'s, field for field, slot for slot.
//!
//! What goes out – the views, the queries' results, the errors – is
//! written: `impl WriteFlat<FieldKey>` for every struct and enum reached
//! from them, `QueryOutcome::to_flat`, `ViewsQueryOutcome::to_flat` and
//! `ProcessingError::to_flat` at the roots. What comes in – the shell's
//! commands, queries and the arguments it pulls a view with – is read:
//! `impl ReadFlat<FieldKey>` for every struct and enum their parameters
//! reach, `Events::from_flat`, `Queries::from_flat` and
//! `ViewsQuery::from_flat` at the roots – and what a shell opens the app
//! with, the type marked `#[amboss::shell_open]`, read by `open_from_flat`; a
//! malformed buffer is `ProcessingError::Malformed`, a value its type's
//! validating function (`#[amboss::validated(by = …)]`) refuses
//! `ProcessingError::RefusedArgument`, naming the parameter.
//!
//! A struct's fields are reached as Rust's privacy allows the generated
//! `api` module: `pub` ones (and the crate's own `pub(crate)` ones)
//! directly, a type marked `#[amboss::validated]` through its handout, a
//! model through its keyed one. Anything else is a compile error naming
//! the type – no macro reaches into another module. A received struct is
//! built from its fields when they are plain data (`pub`), else through
//! its validating function.
//!
//! A struct all of whose fields are fixed-size is the `.fbs`'s `struct`:
//! written inline (`InlineStruct`, its bytes at flatc's offsets) where a
//! table, a vector or another struct holds it, and read from there
//! (`FlatStruct`); a validated one is built by its validating function, as
//! a table's struct is.
//!
//! A `HashMap` or `HashSet` is written sorted, so equal content writes
//! equal bytes – a pull hands nothing where the view's bytes have the
//! digest the shell holds: by its key's `Ord` where the key's type derives
//! it (about twice as fast, measured), by the key's written bytes where
//! not. What a shell sends is read into a map or a set of the core's own,
//! in any order: the typed layers write it unsorted.

use std::cell::Cell;
use std::collections::BTreeSet;

use amboss_schema::{
    CallKind, CallRoot, CrossingType, ERROR_MESSAGE, EVENT_MESSAGE, Field, FlatType, Indirection,
    MapKind, Mapped, ModelRoots, OPEN_ANSWER, OPEN_MESSAGE, OPEN_VIEWS, Origin, PHRASE_UNION,
    QUERY_MESSAGE, Roots, Scalar, Schema, Seq, Shape, ShellFnRoot, StructField, StructLayout, Text,
    TypeRegistry, UnionMember, ViewRoot, Width, emit_fbs, part_reachable, reachable,
    view_args_table,
};
use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};
use parse_rust_file_macro::parsing::scan_crate::{derives, is_marked};
use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, format_ident, quote};
use syn::{Fields, Ident, Item, ItemEnum, ItemStruct, Visibility};

mod shell_fns;

/// What the flat API is generated from.
pub(crate) struct FlatInput<'a> {
    pub(crate) registry: &'a TypeRegistry,
    /// The items the generator writes itself that cross:
    /// `ProcessingError`, `ViewKind`.
    pub(crate) generated: Vec<Item>,
    /// Every root: the views, the shell's commands and queries, the error,
    /// `ViewKind`.
    pub(crate) roots: Roots,
    /// Every query of every model, by model, crossing or not – the
    /// variants of `QueryOutcome`, which `to_flat` matches.
    pub(crate) all_queries: Vec<(Ident, Vec<Ident>)>,
    /// The shell functions (`#[amboss::shell_fn]`), in the order of their
    /// kinds – as `roots.shell_fns` names them.
    pub(crate) shell_fns: Vec<crate::shell_fn::ShellFn>,
    /// The function returning the app's constants (`#[amboss::shell_start]`),
    /// which the open's answer calls – as `roots.answer` names its type.
    pub(crate) start: Option<crate::shell_start::ShellStart>,
}

impl FlatInput<'_> {
    /// The whole schema, mapped once – as the macro maps it for its writers
    /// and readers and the app's codegen step for the shells'
    /// (`crate::codegen`): what no shell could read is refused, every
    /// problem at once.
    pub(crate) fn schema(&self) -> Result<Schema, amboss_schema::SchemaError> {
        reachable(self.registry, &self.generated, &self.roots)
    }
}

/// What [`generate_flat`] writes: the items, and whether the app words a
/// type (`#[amboss::worded]`) – its capabilities then hold the phrasing.
pub(crate) struct FlatItems {
    pub(crate) items: TokenStream,
    pub(crate) phrases: bool,
}

/// The writers, the readers and the roots' functions.
pub(crate) fn generate_flat(input: &FlatInput) -> syn::Result<FlatItems> {
    // Its `.fbs` is the shells' (`flatc`).
    let all = input.schema().map_err(schema_error)?;
    let fbs = emit_fbs(&all.types);
    let outgoing = part_reachable(input.registry, &input.generated, &outgoing(&input.roots))
        .map_err(schema_error)?;
    let incoming = part_reachable(input.registry, &input.generated, &incoming(&input.roots))
        .map_err(schema_error)?;
    let writer = Flat::new(input, &outgoing);
    let reader = Flat::new(input, &incoming);
    let (write_impls, read_impls) = match (writer.write_impls(), reader.read_impls()) {
        (Ok(write_impls), Ok(read_impls)) => (write_impls, read_impls),
        (Err(mut refused), Err(more)) => {
            refused.combine(more);
            return Err(refused);
        }
        (Err(refused), _) | (_, Err(refused)) => return Err(refused),
    };
    let error_to_flat = writer.error_to_flat()?;
    let outcome_to_flat = writer.outcome_to_flat(&input.roots, &input.all_queries)?;
    let views_outcome_to_flat = writer.views_outcome_to_flat(&input.roots.views)?;
    let events_from_flat = reader.calls_from_flat(&input.roots.models, CallKind::Command)?;
    let queries_from_flat = reader.calls_from_flat(&input.roots.models, CallKind::Query)?;
    let views_from_flat = reader.views_from_flat(&input.roots.views)?;
    let open_from_flat = reader.open_from_flat(input.roots.open.as_ref())?;
    let open_views_from_flat = reader.open_views_from_flat(input.roots.open_views)?;
    let open_answer_to_flat =
        writer.open_answer_to_flat(input.roots.answer.is_some(), input.start.as_ref())?;
    let open_items = open_items(input.roots.answer.is_some() || input.roots.open_views);
    let shell_fns = shell_fns::generate(&reader, &writer, &input.shell_fns)?;
    let phrases = writer.phrases();
    let items = quote! {
        /// What crosses to the shells as FlatBuffers, as the `.fbs` the
        /// shells' readers are written from (`flatc`): the schema these
        /// writers and readers hold to.
        pub const FLAT_SCHEMA: &str = #fbs;

        impl ::core::convert::From<::amboss_core::flat::FlatError> for ProcessingError {
            fn from(error: ::amboss_core::flat::FlatError) -> Self {
                match error {
                    ::amboss_core::flat::FlatError::Malformed(reason) => {
                        ProcessingError::Malformed { reason }
                    }
                    ::amboss_core::flat::FlatError::Refused { field, reason, refusal } => {
                        ProcessingError::RefusedArgument { field, reason, refusal }
                    }
                }
            }
        }
        #write_impls
        #read_impls
        #error_to_flat
        #outcome_to_flat
        #views_outcome_to_flat
        #events_from_flat
        #queries_from_flat
        #views_from_flat
        #open_from_flat
        #open_items
        #open_views_from_flat
        #open_answer_to_flat
        #shell_fns
    };
    Ok(FlatItems { items, phrases })
}

/// The types of the open (`amboss_schema::open_items`): `OpenView` and
/// `OpenedView` re-exported from `amboss_core::flat` and `OpenFailure` from
/// `amboss_core` – the runtime makes them –, and `OpenOutcome`, written
/// here.
fn open_items(opens: bool) -> TokenStream {
    if !opens {
        return TokenStream::new();
    }
    let outcome = amboss_schema::open_items()
        .into_iter()
        .find_map(|item| match item {
            Item::Enum(item) if item.ident == "OpenOutcome" => Some(item),
            _ => None,
        });
    quote! {
        pub use ::amboss_core::flat::{OpenView, OpenedView};
        pub use ::amboss_core::OpenFailure;

        #outcome

        impl ::core::convert::From<
            ::core::result::Result<
                ::std::vec::Vec<OpenedView>,
                ::amboss_core::OpenFailed<ProcessingError>,
            >,
        > for OpenOutcome {
            /// The views pulled at the open, or the error it failed with,
            /// its display text, why and whether opening again may work.
            fn from(
                opened: ::core::result::Result<
                    ::std::vec::Vec<OpenedView>,
                    ::amboss_core::OpenFailed<ProcessingError>,
                >,
            ) -> Self {
                match opened {
                    ::core::result::Result::Ok(views) => OpenOutcome::Opened { views },
                    ::core::result::Result::Err(failed) => OpenOutcome::Failed {
                        message: ::std::string::ToString::to_string(&failed.error),
                        error: failed.error,
                        reason: failed.reason,
                        may_open_again: failed.reason.may_open_again(),
                    },
                }
            }
        }
    }
}

/// The schema's problems as the compiler tells them: an error of its own
/// for each name that has to change, one for the rest.
fn schema_error(error: amboss_schema::SchemaError) -> syn::Error {
    let mut errors = error
        .messages()
        .into_iter()
        .map(|message| syn::Error::new(Span::call_site(), message));
    let Some(mut all) = errors.next() else {
        return syn::Error::new(Span::call_site(), error);
    };
    all.extend(errors);
    all
}

/// The roots whose types go out: the views' returns, the queries'
/// results, the error, `ViewKind`.
fn outgoing(roots: &Roots) -> Roots {
    Roots {
        views: roots
            .views
            .iter()
            .map(|view| ViewRoot {
                name: view.name.clone(),
                params: Vec::new(),
                returns: view.returns.clone(),
            })
            .collect(),
        models: roots
            .models
            .iter()
            .map(|model| ModelRoots {
                model: model.model.clone(),
                commands: Vec::new(),
                queries: model
                    .queries
                    .iter()
                    .map(|query| CallRoot {
                        name: query.name.clone(),
                        params: Vec::new(),
                        returns: query.returns.clone(),
                    })
                    .collect(),
            })
            .collect(),
        error: roots.error.clone(),
        open: None,
        answer: roots.answer.clone(),
        open_views: false,
        shell_fns: roots
            .shell_fns
            .iter()
            .map(|shell_fn| ShellFnRoot {
                name: shell_fn.name.clone(),
                params: None,
                returns: shell_fn.returns.clone(),
            })
            .collect(),
        types: roots.types.clone(),
    }
}

/// The roots whose types come in: the shell's commands' and queries'
/// parameters, the arguments it pulls the views with, what it opens the
/// app with, `ViewKind`.
fn incoming(roots: &Roots) -> Roots {
    Roots {
        views: roots
            .views
            .iter()
            .map(|view| ViewRoot {
                name: view.name.clone(),
                params: view.params.clone(),
                returns: None,
            })
            .collect(),
        models: roots
            .models
            .iter()
            .map(|model| ModelRoots {
                model: model.model.clone(),
                commands: model.commands.clone(),
                queries: model
                    .queries
                    .iter()
                    .map(|query| CallRoot {
                        name: query.name.clone(),
                        params: query.params.clone(),
                        returns: None,
                    })
                    .collect(),
            })
            .collect(),
        error: None,
        open: roots.open.clone(),
        answer: None,
        open_views: roots.open_views,
        shell_fns: roots
            .shell_fns
            .iter()
            .map(|shell_fn| ShellFnRoot {
                name: shell_fn.name.clone(),
                params: shell_fn.params.clone(),
                returns: None,
            })
            .collect(),
        types: roots.types.clone(),
    }
}

/// How the generated code reaches a struct's fields.
enum Access {
    /// `&self.field`: `pub`, or the crate's own `pub(crate)`.
    Direct,
    /// `self.amboss_fields().field`: the type is marked `validated`.
    Validated,
    /// `self.amboss_fields(FieldKey { .. }).field`: a model.
    Model,
}

/// The fields of a table, a union member or a call: where they are read
/// from or written to.
struct Flat<'a> {
    registry: &'a TypeRegistry,
    generated: &'a [Item],
    schema: &'a Schema,
    names: Cell<usize>,
    /// The schema types that hold a worded value (`#[amboss::worded]`), all
    /// the way down: written with the app's phrasing (`WriteWorded`).
    holding: BTreeSet<String>,
    /// The worded types the schema holds: a `Phrasing` method each.
    worded: Vec<Ident>,
}

/// Where the generated code finds the traits and the checked reader.
fn flat_path() -> TokenStream {
    quote!(::amboss_core::flat)
}

impl<'a> Flat<'a> {
    fn new(input: &'a FlatInput, schema: &'a Schema) -> Self {
        Self {
            registry: input.registry,
            generated: &input.generated,
            schema,
            names: Cell::new(0),
            holding: holding_worded(schema),
            worded: schema.worded(),
        }
    }

    /// Whether the app words a type: its views are written with the
    /// phrasing the capabilities hold.
    fn phrases(&self) -> bool {
        !self.worded.is_empty()
    }

    /// Whether a value of the mapping holds a worded one.
    fn holds_worded(&self, mapped: &Mapped) -> bool {
        mapped.worded().is_some()
            || mapped
                .flat()
                .is_some_and(|flat| flat.names().iter().any(|name| self.holding.contains(name)))
    }

    /// A name no other binding of the generated code takes.
    fn fresh(&self, stem: &str) -> Ident {
        let n = self.names.get();
        self.names.set(n + 1);
        format_ident!("{stem}_{n}")
    }

    fn table_fields(&self, name: &str) -> syn::Result<&'a [Field]> {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Table(fields)) => Ok(fields),
            _ => Err(problem(format!("the schema holds no table `{name}`"))),
        }
    }

    fn struct_layout(&self, name: &str) -> syn::Result<&'a StructLayout> {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Struct(layout)) => Ok(layout),
            _ => Err(problem(format!("the schema holds no struct `{name}`"))),
        }
    }

    fn union_members(&self, name: &str) -> syn::Result<&'a [UnionMember]> {
        match self.schema.get(name).map(|crossing| &crossing.shape) {
            Some(Shape::Union(members)) => Ok(members),
            _ => Err(problem(format!("the schema holds no union `{name}`"))),
        }
    }

    fn find_struct(&self, name: &str) -> Option<&'a ItemStruct> {
        self.generated
            .iter()
            .find_map(|item| match item {
                Item::Struct(item) if item.ident == name => Some(item),
                _ => None,
            })
            .or_else(|| self.registry.get_struct(name))
    }

    fn find_enum(&self, name: &str) -> Option<&'a ItemEnum> {
        self.generated
            .iter()
            .find_map(|item| match item {
                Item::Enum(item) if item.ident == name => Some(item),
                _ => None,
            })
            .or_else(|| self.registry.get_enum(name))
    }

    fn is_generated(&self, name: &str) -> bool {
        self.generated.iter().any(|item| match item {
            Item::Struct(item) => item.ident == name,
            Item::Enum(item) => item.ident == name,
            _ => false,
        })
    }

    /// The path the generated code names a struct or an enum by.
    fn path_of(&self, ident: &Ident) -> syn::Result<TokenStream> {
        let name = ident.to_string();
        if self.is_generated(&name) {
            return Ok(quote!(#ident));
        }
        self.registry
            .module_of(&name)
            .map(|module| quote!(#module::#ident))
            .ok_or_else(|| problem(format!("the scan holds no module of `{name}`")))
    }

    /// Whether the generated code reaches a field of a type in `module`.
    fn reaches(&self, field: &syn::Field, module: Option<&syn::Path>) -> bool {
        match &field.vis {
            Visibility::Public(_) => true,
            Visibility::Restricted(restricted) => {
                restricted.path.is_ident("crate")
                    && module.is_none_or(|module| {
                        module
                            .segments
                            .first()
                            .is_some_and(|segment| segment.ident == "crate")
                    })
            }
            Visibility::Inherited => module.is_none(),
        }
    }

    /// How the generated code reaches the struct's fields; a struct whose
    /// fields it cannot reach is refused, named.
    fn access(&self, item: &ItemStruct) -> syn::Result<Access> {
        let name = item.ident.to_string();
        if derives(&item.attrs, "Model") {
            return Ok(Access::Model);
        }
        let module = if self.is_generated(&name) {
            None
        } else {
            self.registry.module_of(&name)
        };
        if item.fields.iter().all(|field| self.reaches(field, module)) {
            return Ok(Access::Direct);
        }
        if is_marked(&item.attrs, "validated") {
            return Ok(Access::Validated);
        }
        Err(problem(format!(
            "`{name}` crosses to the shells, but its fields are private: mark it \
             `#[amboss::validated]`, or make its fields `pub` (plain data)"
        )))
    }

    /// Whether the type derives `trait_name` (`Ord`): read from its
    /// declaration.
    fn derives(&self, ident: &Ident, trait_name: &str) -> bool {
        let name = ident.to_string();
        self.find_struct(&name)
            .map(|item| derives(&item.attrs, trait_name))
            .or_else(|| {
                self.find_enum(&name)
                    .map(|item| derives(&item.attrs, trait_name))
            })
            .unwrap_or(false)
    }

    /// Whether the type has an order the generated code may sort by: a
    /// derived `Ord` (consistent with its `Eq`), all the way down.
    fn has_ord(&self, mapped: &Mapped) -> bool {
        match mapped {
            Mapped::Scalar { scalar, .. } => !matches!(scalar, Scalar::F32 | Scalar::F64),
            Mapped::Text(_) | Mapped::Bytes(_) | Mapped::Uuid | Mapped::Unit => true,
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { ident, .. }
            | Mapped::Newtype { ident, .. } => self.derives(ident, "Ord"),
            Mapped::Indirect { inner, .. } | Mapped::Option { inner, .. } => self.has_ord(inner),
            Mapped::Seq { seq, inner, .. } => !matches!(seq, Seq::HashSet) && self.has_ord(inner),
            Mapped::Map {
                map, key, value, ..
            } => matches!(map, MapKind::BTreeMap) && self.has_ord(key) && self.has_ord(value),
            Mapped::Tuple { items, .. } => items.iter().all(|item| self.has_ord(item)),
            Mapped::Absent => false,
        }
    }

    // ---- writing ----

    /// `impl WriteFlat<FieldKey>` for every struct and enum of the schema.
    fn write_impls(&self) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let mut impls = TokenStream::new();
        let mut refused = None;
        for crossing in &self.schema.types {
            let ident = match &crossing.origin {
                Origin::Scanned { ident, .. } | Origin::Generated { ident } => ident,
                _ => continue,
            };
            let path = self.path_of(ident)?;
            let body = match &crossing.shape {
                Shape::Table(fields) => self.write_struct(crossing, fields),
                Shape::Struct(layout) => self.write_inline(crossing, layout),
                Shape::Union(members) => self.write_union(crossing, ident, members),
                Shape::Enum { .. } => self.write_enum(crossing, ident),
            };
            let body = match body {
                Ok(body) => body,
                Err(error) => {
                    combine(&mut refused, error);
                    continue;
                }
            };
            let written = match &crossing.shape {
                Shape::Table(_) => quote!(#flat::TableOffset),
                Shape::Struct(layout) => {
                    let size = proc_macro2::Literal::usize_unsuffixed(layout.size);
                    let align = proc_macro2::Literal::usize_unsuffixed(layout.align);
                    quote!(#flat::InlineStruct<#size, #align>)
                }
                Shape::Union(_) => quote!(#flat::UnionOffset),
                Shape::Enum { repr, .. } => scalar_type(*repr),
            };
            impls.extend(if self.holding.contains(&crossing.name) {
                quote! {
                    impl #flat::WriteWorded<FieldKey, dyn Phrasing> for #path {
                        type Written = #written;
                        fn write_worded(
                            &self,
                            fbb: &mut #flat::flatbuffers::FlatBufferBuilder<'_>,
                            phrasing: &dyn Phrasing,
                        ) -> #written {
                            #body
                        }
                    }
                }
            } else {
                quote! {
                    impl #flat::WriteFlat<FieldKey> for #path {
                        type Written = #written;
                        fn write_flat(
                            &self,
                            fbb: &mut #flat::flatbuffers::FlatBufferBuilder<'_>,
                        ) -> #written {
                            #body
                        }
                    }
                }
            });
        }
        match self.phrasing() {
            Ok(phrasing) => impls.extend(phrasing),
            Err(error) => combine(&mut refused, error),
        }
        match refused {
            Some(refused) => Err(refused),
            None => Ok(impls),
        }
    }

    /// The app's phrasing of what it marks `#[amboss::worded]`: the trait
    /// `Phrasing`, a method per worded type a view holds, and each worded
    /// type written by its method – nothing for an app that words none.
    fn phrasing(&self) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if !self.phrases() {
            return Ok(TokenStream::new());
        }
        let mut methods = Vec::new();
        let mut impls = Vec::new();
        for ident in &self.worded {
            let path = self.path_of(ident)?;
            let method = phrasing_method(ident)?;
            let doc = format!(
                " `{ident}` as its phrase: the app's phrase of the value (its `phrase_of`), \
                 written as the union `{PHRASE_UNION}` (`amboss_i18n::Phrases::write_flat`)."
            );
            methods.push(quote! {
                #[doc = #doc]
                fn #method(
                    &self,
                    value: &#path,
                    fbb: &mut #flat::flatbuffers::FlatBufferBuilder<'_>,
                ) -> #flat::UnionOffset;
            });
            impls.push(quote! {
                impl #flat::WriteWorded<FieldKey, dyn Phrasing> for #path {
                    type Written = #flat::UnionOffset;
                    fn write_worded(
                        &self,
                        fbb: &mut #flat::flatbuffers::FlatBufferBuilder<'_>,
                        phrasing: &dyn Phrasing,
                    ) -> #flat::UnionOffset {
                        phrasing.#method(self, fbb)
                    }
                }
            });
        }
        Ok(quote! {
            /// How the app words what it marks `#[amboss::worded]`: each
            /// such value a view holds is handed to the shells as its
            /// phrase, the union `TextPhrase` of the app's phrases' part –
            /// a method per worded type. The app's bridge implements it
            /// with the app's function to its phrase (`phrase_of`) and
            /// hands it with the capabilities (`AppCapabilitiesImpl::new`'s
            /// last argument, its `phrasing`): every pull writes its view
            /// with it. The core knows no text.
            pub trait Phrasing:
                ::core::fmt::Debug + ::core::marker::Send + ::core::marker::Sync + 'static
            {
                #(#methods)*
            }

            #(#impls)*
        })
    }

    fn write_struct(&self, crossing: &CrossingType, fields: &[Field]) -> syn::Result<TokenStream> {
        let item = self
            .find_struct(&crossing.name)
            .ok_or_else(|| problem(format!("no struct `{}`", crossing.name)))?;
        let access = self.access(item)?;
        let (prelude, base) = match access {
            Access::Direct => (TokenStream::new(), None),
            Access::Validated => (
                quote!(let fields = self.amboss_fields();),
                Some(quote!(fields)),
            ),
            Access::Model => (
                quote!(let fields = self.amboss_fields(FieldKey { _sealed: () });),
                Some(quote!(fields)),
            ),
        };
        let values = fields
            .iter()
            .map(|field| {
                let member = field
                    .member
                    .as_ref()
                    .ok_or_else(|| problem(format!("`{}` names no member", crossing.name)))?;
                Ok(match &base {
                    None => quote!(&self.#member),
                    Some(base) => quote!(#base.#member),
                })
            })
            .collect::<syn::Result<Vec<_>>>()?;
        let table = self.table(fields, &values)?;
        Ok(quote!({ #prelude #table }))
    }

    /// A struct's bytes, each field put at its offset of the layout.
    fn write_inline(
        &self,
        crossing: &CrossingType,
        layout: &StructLayout,
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let item = self
            .find_struct(&crossing.name)
            .ok_or_else(|| problem(format!("no struct `{}`", crossing.name)))?;
        let (prelude, base) = match self.access(item)? {
            Access::Direct => (TokenStream::new(), None),
            Access::Validated => (
                quote!(let fields = self.amboss_fields();),
                Some(quote!(fields)),
            ),
            Access::Model => (
                quote!(let fields = self.amboss_fields(FieldKey { _sealed: () });),
                Some(quote!(fields)),
            ),
        };
        let bytes = self.fresh("bytes");
        let mut puts = Vec::new();
        for field in &layout.fields {
            let member = &field.member;
            let value = match &base {
                None => quote!(&self.#member),
                Some(base) => quote!(#base.#member),
            };
            self.put_inline(
                field,
                &field.mapped,
                &value,
                field.offset,
                &bytes,
                &mut puts,
            )?;
        }
        Ok(quote!({
            let _ = fbb;
            #prelude
            let mut #bytes = #flat::InlineStruct::zeroed();
            #(#puts)*
            #bytes
        }))
    }

    /// The puts of a struct's field's value (`&T`) at `at`: an array's
    /// elements one after the other.
    fn put_inline(
        &self,
        field: &StructField,
        mapped: &Mapped,
        value: &TokenStream,
        at: usize,
        bytes: &Ident,
        puts: &mut Vec<TokenStream>,
    ) -> syn::Result<()> {
        let flat = flat_path();
        let offset = proc_macro2::Literal::usize_unsuffixed(at);
        match mapped {
            Mapped::Scalar { scalar, width } => {
                let tipe = scalar_type(*scalar);
                let written = match width {
                    Width::Exact => quote!(*#value),
                    Width::Usize => quote!((*#value) as u64),
                    Width::Isize => quote!((*#value) as i64),
                };
                puts.push(quote!(#bytes.put::<#tipe>(#offset, #written);));
            }
            Mapped::Enum { repr, .. } => {
                let tipe = scalar_type(*repr);
                puts.push(quote!(#bytes.put::<#tipe>(
                    #offset,
                    #flat::WriteFlat::<FieldKey>::write_flat(#value, fbb),
                );));
            }
            Mapped::Struct { .. } => puts.push(quote!(#bytes.put_struct(
                #offset,
                #flat::WriteFlat::<FieldKey>::write_flat(#value, fbb),
            );)),
            Mapped::Newtype { ident, inner } => {
                let inner_value = self.newtype_field(ident, value)?;
                self.put_inline(field, inner, &inner_value, at, bytes, puts)?;
            }
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                for index in 0..*len {
                    let element = proc_macro2::Literal::usize_unsuffixed(at + index);
                    let index = proc_macro2::Literal::usize_unsuffixed(index);
                    puts.push(quote!(#bytes.put::<u8>(#element, (#value)[#index]);));
                }
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                for index in 0..*len {
                    let element = proc_macro2::Literal::usize_unsuffixed(index);
                    self.put_inline(
                        field,
                        inner,
                        &quote!(&(#value)[#element]),
                        at + index * field.element_size,
                        bytes,
                        puts,
                    )?;
                }
            }
            _ => {
                return Err(problem(format!(
                    "the struct's field `{}` is no fixed-size value",
                    field.name
                )));
            }
        }
        Ok(())
    }

    /// A table of the fields, each written from its value (`&T`).
    fn table(&self, fields: &[Field], values: &[TokenStream]) -> syn::Result<TokenStream> {
        let mut prepared = Vec::new();
        let mut pushed = Vec::new();
        for (field, value) in fields.iter().zip(values) {
            let name = self.fresh("field");
            let written = self.prepare(&field.mapped, value)?;
            prepared.push(quote!(let #name = #written;));
            pushed.push(push(field, &name));
        }
        let start = self.fresh("start");
        Ok(quote!({
            #(#prepared)*
            let #start = fbb.start_table();
            #(#pushed)*
            fbb.end_table(#start)
        }))
    }

    fn write_union(
        &self,
        crossing: &CrossingType,
        ident: &Ident,
        members: &[UnionMember],
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let item = self
            .find_enum(&crossing.name)
            .ok_or_else(|| problem(format!("no enum `{}`", crossing.name)))?;
        let path = self.path_of(ident)?;
        let mut arms = Vec::new();
        for variant in &item.variants {
            let variant_ident = &variant.ident;
            let Some((index, member)) = members
                .iter()
                .enumerate()
                .find(|(_, member)| member.variant == *variant_ident)
            else {
                arms.push(self.absent_arm(&path, variant)?);
                continue;
            };
            let tag = u8::try_from(index + 1)
                .map_err(|_| problem(format!("`{}` has too many variants", crossing.name)))?;
            let fields = self.table_fields(&member.table)?;
            let (pattern, values) = self.bind_variant(&path, variant, fields)?;
            let table = self.table(fields, &values)?;
            arms.push(quote!(#pattern => #flat::UnionOffset::new(#tag, #table),));
        }
        Ok(quote!(match self { #(#arms)* }))
    }

    /// A variant's pattern binding the fields the schema writes, and the
    /// values (`&T`) bound.
    fn bind_variant(
        &self,
        path: &TokenStream,
        variant: &syn::Variant,
        fields: &[Field],
    ) -> syn::Result<(TokenStream, Vec<TokenStream>)> {
        let variant_ident = &variant.ident;
        let names: Vec<(syn::Member, Ident)> = fields
            .iter()
            .map(|field| {
                field
                    .member
                    .clone()
                    .map(|member| (member, self.fresh("bound")))
                    .ok_or_else(|| problem(format!("`{variant_ident}` names no member")))
            })
            .collect::<syn::Result<_>>()?;
        let values = names.iter().map(|(_, name)| quote!(#name)).collect();
        let pattern = match &variant.fields {
            Fields::Unit => quote!(#path::#variant_ident),
            Fields::Named(_) => {
                let bound = names.iter().map(|(member, name)| quote!(#member: #name));
                quote!(#path::#variant_ident { #(#bound,)* .. })
            }
            Fields::Unnamed(unnamed) => {
                let positions = (0..unnamed.unnamed.len()).map(|index| {
                    names
                        .iter()
                        .find(|(member, _)| *member == syn::Member::Unnamed(index.into()))
                        .map(|(_, name)| quote!(#name))
                        .unwrap_or_else(|| quote!(_))
                });
                quote!(#path::#variant_ident(#(#positions),*))
            }
        };
        Ok((pattern, values))
    }

    /// The arm of a variant the schema leaves out – it holds a type
    /// without values, so no value of it exists.
    fn absent_arm(&self, path: &TokenStream, variant: &syn::Variant) -> syn::Result<TokenStream> {
        let variant_ident = &variant.ident;
        let (position, derefs) = variant
            .fields
            .iter()
            .enumerate()
            .find_map(|(index, field)| {
                self.empty_enum_derefs(&field.ty)
                    .map(|derefs| (index, derefs))
            })
            .ok_or_else(|| {
                problem(format!(
                    "the variant `{variant_ident}` is left out of the schema but holds no type \
                     without values"
                ))
            })?;
        let never = self.fresh("never");
        let stars = (0..derefs).map(|_| quote!(*));
        let pattern = match &variant.fields {
            Fields::Named(named) => {
                let member = named
                    .named
                    .iter()
                    .nth(position)
                    .and_then(|field| field.ident.clone())
                    .ok_or_else(|| problem(format!("`{variant_ident}` has no field {position}")))?;
                quote!(#path::#variant_ident { #member: #never, .. })
            }
            Fields::Unnamed(unnamed) => {
                let positions = (0..unnamed.unnamed.len()).map(|index| {
                    if index == position {
                        quote!(#never)
                    } else {
                        quote!(_)
                    }
                });
                quote!(#path::#variant_ident(#(#positions),*))
            }
            Fields::Unit => {
                return Err(problem(format!(
                    "the unit variant `{variant_ident}` is left out of the schema"
                )));
            }
        };
        Ok(quote!(#pattern => match #(#stars)* #never {},))
    }

    /// The dereferences from a field bound by reference to the empty enum it
    /// holds (`&Never`: 1, `Box<Never>`: 2), when it holds one.
    fn empty_enum_derefs(&self, tipe: &syn::Type) -> Option<usize> {
        match tipe {
            syn::Type::Reference(reference) => {
                self.empty_enum_derefs(&reference.elem).map(|n| n + 1)
            }
            syn::Type::Paren(paren) => self.empty_enum_derefs(&paren.elem),
            syn::Type::Path(path) => {
                let segment = path.path.segments.last()?;
                match segment.ident.to_string().as_str() {
                    "Box" | "Arc" | "Rc" => match &segment.arguments {
                        syn::PathArguments::AngleBracketed(arguments) => {
                            arguments.args.iter().find_map(|argument| match argument {
                                syn::GenericArgument::Type(inner) => {
                                    self.empty_enum_derefs(inner).map(|n| n + 1)
                                }
                                _ => None,
                            })
                        }
                        _ => None,
                    },
                    name => self
                        .find_enum(name)
                        .filter(|item| item.variants.is_empty())
                        .map(|_| 1),
                }
            }
            _ => None,
        }
    }

    fn write_enum(&self, crossing: &CrossingType, ident: &Ident) -> syn::Result<TokenStream> {
        let item = self
            .find_enum(&crossing.name)
            .ok_or_else(|| problem(format!("no enum `{}`", crossing.name)))?;
        let path = self.path_of(ident)?;
        let arms = item.variants.iter().enumerate().map(|(index, variant)| {
            let variant_ident = &variant.ident;
            let value = proc_macro2::Literal::usize_unsuffixed(index);
            quote!(#path::#variant_ident => #value,)
        });
        Ok(quote!({
            let _ = fbb;
            match self { #(#arms)* }
        }))
    }

    /// The value written for `value` (an expression of `&T`): a scalar, an
    /// offset, a union, or an `Option` of one for an optional field.
    fn prepare(&self, mapped: &Mapped, value: &TokenStream) -> syn::Result<TokenStream> {
        let flat = flat_path();
        Ok(match mapped {
            Mapped::Scalar { width, .. } => match width {
                Width::Exact => quote!(*#value),
                Width::Usize => quote!((*#value) as u64),
                Width::Isize => quote!((*#value) as i64),
            },
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
                if !self.holding.contains(&ident.to_string()) =>
            {
                quote!(#flat::WriteFlat::<FieldKey>::write_flat(#value, fbb))
            }
            // What holds a worded value, and a worded value itself: with the
            // phrasing of the view's writer.
            Mapped::Enum { .. }
            | Mapped::Table { .. }
            | Mapped::Struct { .. }
            | Mapped::Union { .. }
            | Mapped::Worded { .. } => {
                quote!(#flat::WriteWorded::<FieldKey, dyn Phrasing>::write_worded(
                    #value, fbb, phrasing,
                ))
            }
            Mapped::Text(_) => {
                quote!(fbb.create_string(::core::convert::AsRef::<str>::as_ref(#value)))
            }
            Mapped::Bytes(_) => {
                quote!(fbb.create_vector(::core::convert::AsRef::<[u8]>::as_ref(#value)))
            }
            Mapped::Uuid => quote!(fbb.create_vector((#value).as_bytes().as_slice())),
            Mapped::Unit => quote!({
                let _ = #value;
                #flat::empty_table(fbb)
            }),
            Mapped::Newtype { ident, inner } => {
                let inner_value = self.newtype_field(ident, value)?;
                self.prepare(inner, &inner_value)?
            }
            Mapped::Indirect { inner, .. } => self.prepare(inner, &quote!(&**#value))?,
            Mapped::Option { inner, wrapper } => {
                let item = self.fresh("item");
                let written = match wrapper {
                    None => self.prepare(inner, &quote!(#item))?,
                    Some(wrapper) => {
                        let fields = self.table_fields(wrapper)?;
                        self.table(fields, &[quote!(#item)])?
                    }
                };
                quote!(match #value {
                    ::core::option::Option::Some(#item) => ::core::option::Option::Some(#written),
                    ::core::option::Option::None => ::core::option::Option::None,
                })
            }
            Mapped::Seq { seq, inner, entry } => {
                let item = self.fresh("item");
                let items = self.fresh("items");
                let element = match entry {
                    Some(entry) => {
                        let fields = self.table_fields(entry)?;
                        self.table(fields, &[quote!(#item)])?
                    }
                    None => self.prepare(inner, &quote!(#item))?,
                };
                let iter = match seq {
                    Seq::HashSet => self.sorted_elements(inner, value)?,
                    _ => quote!((#value).iter()),
                };
                // A vector of structs is one block of their bytes.
                let vector = match (entry, inner.flat()) {
                    (None, Some(FlatType::Struct(_))) => quote!(#flat::struct_vector(fbb, &#items)),
                    _ => quote!(fbb.create_vector(&#items)),
                };
                quote!({
                    let #items: ::std::vec::Vec<_> = #iter.map(|#item| #element).collect();
                    #vector
                })
            }
            Mapped::Map {
                map,
                key,
                value: map_value,
                entry,
            } => {
                let key_item = self.fresh("key");
                let value_item = self.fresh("value");
                let entries = self.fresh("entries");
                let fields = self.table_fields(entry)?;
                let element = self.table(fields, &[quote!(#key_item), quote!(#value_item)])?;
                let iter = match map {
                    MapKind::HashMap => self.sorted_entries(key, value)?,
                    MapKind::BTreeMap => quote!((#value).iter()),
                };
                let _ = map_value;
                quote!({
                    let #entries: ::std::vec::Vec<_> = #iter
                        .map(|(#key_item, #value_item)| #element)
                        .collect();
                    fbb.create_vector(&#entries)
                })
            }
            Mapped::Tuple { name, items } => {
                let fields = self.table_fields(name)?;
                let values: Vec<TokenStream> = (0..items.len())
                    .map(|index| {
                        let index = syn::Index::from(index);
                        quote!(&(#value).#index)
                    })
                    .collect();
                self.table(fields, &values)?
            }
            Mapped::Absent => {
                return Err(problem(
                    "a value of a type without values is written".to_string(),
                ));
            }
        })
    }

    /// The inner field of a newtype (`&T`), as Rust's privacy lets the
    /// generated code reach it.
    fn newtype_field(&self, ident: &Ident, value: &TokenStream) -> syn::Result<TokenStream> {
        let name = ident.to_string();
        let item = self
            .find_struct(&name)
            .ok_or_else(|| problem(format!("no struct `{name}`")))?;
        Ok(match self.access(item)? {
            Access::Direct => quote!(&(#value).0),
            Access::Validated => quote!((#value).amboss_fields().0),
            Access::Model => {
                return Err(problem(format!("the model `{name}` is no newtype")));
            }
        })
    }

    /// A one-field table of `value` (`&T`), for the sort by written bytes.
    fn key_table(&self, mapped: &Mapped, value: &TokenStream) -> syn::Result<TokenStream> {
        let flat_type = mapped
            .flat()
            .ok_or_else(|| problem("a key without values is sorted".to_string()))?;
        let field = Field {
            name: "key".to_string(),
            member: None,
            mapped: mapped.clone(),
            flat: flat_type,
            slot: 0,
        };
        self.table(std::slice::from_ref(&field), std::slice::from_ref(value))
    }

    /// A `HashSet`'s elements in one order.
    fn sorted_elements(&self, element: &Mapped, set: &TokenStream) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if self.has_ord(element) {
            let sorted = self.fresh("sorted");
            return Ok(quote!({
                let mut #sorted: ::std::vec::Vec<_> = (#set).iter().collect();
                #sorted.sort();
                #sorted
            }
            .into_iter()));
        }
        let item = self.fresh("item");
        let table = self.key_table(element, &quote!(#item))?;
        Ok(quote!(#flat::sorted_by_written(
            (#set).iter().map(|#item| (#item, ())),
            |#item, fbb| #table,
        )
        .into_iter()
        .map(|(#item, ())| #item)))
    }

    /// A `HashMap`'s entries in one order.
    fn sorted_entries(&self, key: &Mapped, map: &TokenStream) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if self.has_ord(key) {
            let sorted = self.fresh("sorted");
            return Ok(quote!({
                let mut #sorted: ::std::vec::Vec<_> = (#map).iter().collect();
                #sorted.sort_by(|a, b| a.0.cmp(b.0));
                #sorted
            }
            .into_iter()));
        }
        let item = self.fresh("key");
        let table = self.key_table(key, &quote!(#item))?;
        Ok(quote!(#flat::sorted_by_written((#map).iter(), |#item, fbb| #table).into_iter()))
    }

    /// `ProcessingError::to_flat`: the error under `ErrorMessage`, beside
    /// its display text (`message`).
    fn error_to_flat(&self) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let fields = self.table_fields(ERROR_MESSAGE)?;
        let values: Vec<TokenStream> = fields
            .iter()
            .map(|field| match field.name.as_str() {
                "message" => quote!(&::std::string::ToString::to_string(self)),
                _ => quote!(self),
            })
            .collect();
        let table = self.table(fields, &values)?;
        Ok(quote! {
            impl ProcessingError {
                /// The error as the shells read it: an `ErrorMessage`, the
                /// error and its display text.
                pub fn to_flat(&self) -> ::std::vec::Vec<u8> {
                    let mut builder = #flat::flatbuffers::FlatBufferBuilder::new();
                    let fbb = &mut builder;
                    let root = #table;
                    #flat::finish(builder, root)
                }
            }
        })
    }

    /// `open_answer_to_flat`: the open's answer – an `OpenAnswer`, the app's
    /// constants (the `#[amboss::shell_start]` function's value, called
    /// here) and the outcome.
    fn open_answer_to_flat(
        &self,
        answers: bool,
        start: Option<&crate::shell_start::ShellStart>,
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if !answers {
            return Ok(TokenStream::new());
        }
        let fields = self.table_fields(OPEN_ANSWER)?;
        let constants = self.fresh("constants");
        let mut values = Vec::new();
        let mut computed = TokenStream::new();
        for field in fields {
            match field.name.as_str() {
                "constants" => {
                    let start = start.ok_or_else(|| {
                        problem(format!(
                            "`{OPEN_ANSWER}` holds constants, but no function is marked \
                             `#[amboss::shell_start]`"
                        ))
                    })?;
                    let module = &start.module;
                    let name = &start.name;
                    computed = quote!(let #constants = #module::#name(););
                    values.push(quote!(&#constants));
                }
                _ => values.push(quote!(outcome)),
            }
        }
        let table = self.table(fields, &values)?;
        Ok(quote! {
            /// The open's answer as the shells read it, an `OpenAnswer`: the
            /// app's constants – its `#[amboss::shell_start]` function's
            /// value, for a failed open too – and the outcome.
            pub fn open_answer_to_flat(outcome: &OpenOutcome) -> ::std::vec::Vec<u8> {
                #computed
                let mut builder = #flat::flatbuffers::FlatBufferBuilder::new();
                let fbb = &mut builder;
                let root = #table;
                #flat::finish(builder, root)
            }
        })
    }

    /// `QueryOutcome::to_flat`: a query's result under its table, a view's
    /// under its root; `None` for a query no shell reads as bytes (one
    /// returning a whole model, a job's check).
    fn outcome_to_flat(
        &self,
        roots: &Roots,
        all_queries: &[(Ident, Vec<Ident>)],
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let mut arms = Vec::new();
        for (model, queries) in all_queries {
            let outcome = format_ident!("{model}QueryOutcome");
            let crossing = roots.models.iter().find(|roots| roots.model == *model);
            for query in queries {
                let variant = pascal_ident(query);
                let table = format!("{model}QueryOutcome_{variant}");
                let crosses = crossing
                    .is_some_and(|roots| roots.queries.iter().any(|root| root.name == *query));
                if !crosses {
                    arms.push(quote!(QueryOutcome::#outcome(#outcome::#variant(_)) => ::core::option::Option::None,));
                    continue;
                }
                let value = self.fresh("value");
                let fields = self.table_fields(&table)?;
                let values: Vec<TokenStream> = fields.iter().map(|_| quote!(#value)).collect();
                let written = self.table(fields, &values)?;
                let binding = if fields.is_empty() {
                    quote!(_)
                } else {
                    quote!(#value)
                };
                arms.push(
                    quote!(QueryOutcome::#outcome(#outcome::#variant(#binding)) => {
                        let mut builder = #flat::flatbuffers::FlatBufferBuilder::new();
                        let fbb = &mut builder;
                        let root = #written;
                        ::core::option::Option::Some(#flat::finish(builder, root))
                    }),
                );
            }
        }
        if !roots.views.is_empty() && self.phrases() {
            arms.push(quote!(QueryOutcome::ViewsQueryOutcome(outcome) => {
                outcome.unworded_to_flat()
            }));
        } else if !roots.views.is_empty() {
            arms.push(quote!(QueryOutcome::ViewsQueryOutcome(outcome) => {
                ::core::option::Option::Some(outcome.to_flat())
            }));
        }
        let body = if arms.is_empty() {
            quote!(match *self {})
        } else {
            quote!(match self { #(#arms)* })
        };
        Ok(quote! {
            impl QueryOutcome {
                /// The result as the shells read it: a query's under its
                /// table (`<Model>QueryOutcome_<Query>`), a view's under its
                /// root; `None` for a query no shell reads as bytes – one
                /// returning a whole model, a job's check.
                pub fn to_flat(&self) -> ::core::option::Option<::std::vec::Vec<u8>> {
                    #body
                }
            }
        })
    }

    /// `ViewsQueryOutcome::to_flat`: a view's value under its root – the
    /// table of the type it returns, or `View_<View>` around it. Nothing
    /// for an app without views.
    fn views_outcome_to_flat(&self, views: &[ViewRoot]) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if views.is_empty() {
            return Ok(TokenStream::new());
        }
        let mut arms = Vec::new();
        let mut unworded = Vec::new();
        for view in views {
            let variant = pascal_ident(&view.name);
            let value = self.fresh("value");
            let root = self
                .schema
                .views
                .iter()
                .find(|table| table.view == view.name)
                .ok_or_else(|| {
                    problem(format!(
                        "the schema holds no root of the view `{}`",
                        view.name
                    ))
                })?;
            let written = if root.table == format!("View_{variant}") {
                let fields = self.table_fields(&root.table)?;
                self.table(fields, &[quote!(#value)])?
            } else {
                self.prepare(&root.mapped, &quote!(#value))?
            };
            let written = quote!({
                let mut builder = #flat::flatbuffers::FlatBufferBuilder::new();
                let fbb = &mut builder;
                let root = #written;
                #flat::finished(builder, root)
            });
            unworded.push(if self.holds_worded(&root.mapped) {
                quote!(ViewsQueryOutcome::#variant(_) => ::core::option::Option::None,)
            } else {
                quote!(ViewsQueryOutcome::#variant(#value) => ::core::option::Option::Some(#written.into_vec()),)
            });
            arms.push(quote!(ViewsQueryOutcome::#variant(#value) => #written,));
        }
        if !self.phrases() {
            return Ok(quote! {
                impl ViewsQueryOutcome {
                    /// The view as the shells read it, under its root: the
                    /// table of the type it returns, or `View_<View>` around it.
                    pub fn to_flat(&self) -> ::std::vec::Vec<u8> {
                        self.to_finished().into_vec()
                    }

                    /// The view as [`Self::to_flat`] writes it, in the
                    /// builder's buffer as written: no copy.
                    pub fn to_finished(&self) -> #flat::Finished {
                        match self { #(#arms)* }
                    }

                    /// The view as a pull writes it.
                    fn to_pulled_flat<Capabilities: runtime_api::AppCapabilities>(
                        &self,
                        capabilities: &Capabilities,
                    ) -> #flat::Finished {
                        let _ = capabilities;
                        self.to_finished()
                    }
                }
            });
        }
        Ok(quote! {
            impl ViewsQueryOutcome {
                /// The view as the shells read it, under its root: the
                /// table of the type it returns, or `View_<View>` around it
                /// – a worded value (`#[amboss::worded]`) as its phrase,
                /// worded by `phrasing`.
                pub fn to_flat(&self, phrasing: &dyn Phrasing) -> ::std::vec::Vec<u8> {
                    self.to_finished(phrasing).into_vec()
                }

                /// The view as [`Self::to_flat`] writes it, in the builder's
                /// buffer as written: no copy.
                pub fn to_finished(&self, phrasing: &dyn Phrasing) -> #flat::Finished {
                    match self { #(#arms)* }
                }

                /// The view as a pull writes it: with the phrasing the
                /// capabilities hold.
                fn to_pulled_flat<Capabilities: runtime_api::AppCapabilities>(
                    &self,
                    capabilities: &Capabilities,
                ) -> #flat::Finished {
                    let phrasing: &dyn Phrasing = &*runtime_api::AppCapabilities::as_app_capabilities(
                        capabilities,
                    )
                    .phrasing;
                    self.to_finished(phrasing)
                }

                /// The view as a query's result (`QueryOutcome::to_flat`):
                /// none for a view holding a worded value, which only a pull
                /// writes – with the phrasing.
                fn unworded_to_flat(&self) -> ::core::option::Option<::std::vec::Vec<u8>> {
                    match self { #(#unworded)* }
                }
            }
        })
    }

    // ---- reading ----

    /// `impl ReadFlat<FieldKey>` for every struct and enum of the schema.
    fn read_impls(&self) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let mut impls = TokenStream::new();
        let mut refused = None;
        for crossing in &self.schema.types {
            let ident = match &crossing.origin {
                Origin::Scanned { ident, .. } | Origin::Generated { ident } => ident,
                _ => continue,
            };
            let path = self.path_of(ident)?;
            let body = match &crossing.shape {
                Shape::Table(fields) => self.read_struct(crossing, &path, fields),
                Shape::Struct(layout) => self.read_inline(crossing, &path, layout),
                Shape::Union(members) => self.read_union(crossing, &path, members),
                Shape::Enum { variants, .. } => self.read_enum(crossing, &path, variants),
            };
            let body = match body {
                Ok(body) => body,
                Err(error) => {
                    combine(&mut refused, error);
                    continue;
                }
            };
            let (from, arg) = match &crossing.shape {
                Shape::Table(_) => (
                    quote!(#flat::FlatTable<'flat>),
                    quote!(table: #flat::FlatTable<'_>),
                ),
                Shape::Struct(_) => (
                    quote!(#flat::FlatStruct<'flat>),
                    quote!(structure: #flat::FlatStruct<'_>),
                ),
                Shape::Union(_) => (
                    quote!(#flat::FlatUnion<'flat>),
                    quote!(union: #flat::FlatUnion<'_>),
                ),
                Shape::Enum { repr, .. } => {
                    let repr_type = scalar_type(*repr);
                    (repr_type.clone(), quote!(value: #repr_type))
                }
            };
            impls.extend(quote! {
                impl #flat::ReadFlat<FieldKey> for #path {
                    type From<'flat> = #from;
                    fn read_flat(#arg) -> ::core::result::Result<Self, #flat::FlatError> {
                        #body
                    }
                }
            });
        }
        match refused {
            Some(refused) => Err(refused),
            None => Ok(impls),
        }
    }

    fn read_struct(
        &self,
        crossing: &CrossingType,
        path: &TokenStream,
        fields: &[Field],
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let item = self
            .find_struct(&crossing.name)
            .ok_or_else(|| problem(format!("no struct `{}`", crossing.name)))?;
        let name = &crossing.name;
        let values = self.read_fields(&item.fields, fields, &quote!(table), name)?;
        if let Some(constructor) = shell_constructor(item)? {
            return Ok(quote!(
                #flat::ShellBuilt::<#path>::shell_built(#path::#constructor(#(#values),*), #name)
            ));
        }
        if derives(&item.attrs, "Model") {
            return Err(problem(format!("a shell sends the model `{name}`")));
        }
        if !is_plain_data(item) {
            return Err(constructor_missing(item));
        }
        let built = build(path, &item.fields, &values);
        Ok(quote!({
            let _ = table;
            ::core::result::Result::Ok(#built)
        }))
    }

    /// A struct read from its bytes: each field at its offset of the
    /// layout, built as a table's struct is.
    fn read_inline(
        &self,
        crossing: &CrossingType,
        path: &TokenStream,
        layout: &StructLayout,
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let item = self
            .find_struct(&crossing.name)
            .ok_or_else(|| problem(format!("no struct `{}`", crossing.name)))?;
        let name = &crossing.name;
        let values = item
            .fields
            .iter()
            .enumerate()
            .map(|(index, rust_field)| {
                let member = match &rust_field.ident {
                    Some(ident) => syn::Member::Named(ident.clone()),
                    None => syn::Member::Unnamed(index.into()),
                };
                let field = layout
                    .fields
                    .iter()
                    .find(|field| field.member == member)
                    .ok_or_else(|| {
                        problem(format!("the struct `{name}` lays out no field {index}"))
                    })?;
                self.read_inline_value(
                    field,
                    &field.mapped,
                    field.offset,
                    &format!("{name}.{}", field.name),
                )
            })
            .collect::<syn::Result<Vec<_>>>()?;
        if let Some(constructor) = shell_constructor(item)? {
            return Ok(quote!(
                #flat::ShellBuilt::<#path>::shell_built(#path::#constructor(#(#values),*), #name)
            ));
        }
        if derives(&item.attrs, "Model") {
            return Err(problem(format!("a shell sends the model `{name}`")));
        }
        if !is_plain_data(item) {
            return Err(constructor_missing(item));
        }
        let built = build(path, &item.fields, &values);
        Ok(quote!(::core::result::Result::Ok(#built)))
    }

    /// The value of a struct's field at `at` of its bytes (`structure`).
    fn read_inline_value(
        &self,
        field: &StructField,
        mapped: &Mapped,
        at: usize,
        place: &str,
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let offset = proc_macro2::Literal::usize_unsuffixed(at);
        Ok(match mapped {
            Mapped::Scalar { scalar, width } => {
                let tipe = scalar_type(*scalar);
                let raw = quote!(structure.scalar::<#tipe>(#offset)?);
                match width {
                    Width::Exact => raw,
                    Width::Usize => quote!(#flat::narrow::<usize, u64>(#raw, #place)?),
                    Width::Isize => quote!(#flat::narrow::<isize, i64>(#raw, #place)?),
                }
            }
            Mapped::Enum { ident, repr } => {
                let path = self.path_of(ident)?;
                let tipe = scalar_type(*repr);
                quote!(<#path as #flat::ReadFlat<FieldKey>>::read_flat(
                    structure.scalar::<#tipe>(#offset)?
                )?)
            }
            Mapped::Struct { ident } => {
                let path = self.path_of(ident)?;
                let size = proc_macro2::Literal::usize_unsuffixed(
                    self.struct_layout(&ident.to_string())?.size,
                );
                quote!(<#path as #flat::ReadFlat<FieldKey>>::read_flat(
                    structure.structure(#offset, #size)?
                )?)
            }
            Mapped::Newtype { ident, inner } => {
                let inner = self.read_inline_value(field, inner, at, place)?;
                self.build_newtype(ident, &inner)?
            }
            Mapped::Bytes(Seq::Array { len: Some(len) }) => {
                let elements = (0..*len).map(|index| {
                    let element = proc_macro2::Literal::usize_unsuffixed(at + index);
                    quote!(structure.scalar::<u8>(#element)?)
                });
                quote!([#(#elements),*])
            }
            Mapped::Seq {
                seq: Seq::Array { len: Some(len) },
                inner,
                entry: None,
            } => {
                let elements = (0..*len)
                    .map(|index| {
                        self.read_inline_value(field, inner, at + index * field.element_size, place)
                    })
                    .collect::<syn::Result<Vec<_>>>()?;
                quote!([#(#elements),*])
            }
            _ => return Err(problem(format!("`{place}` is no fixed-size value"))),
        })
    }

    /// The values of a struct's or a variant's fields in their order: read
    /// from `table` where the schema holds the field, `Default` where it
    /// leaves it out (a field of a type without values: `Vec<Never>`).
    fn read_fields(
        &self,
        rust_fields: &Fields,
        fields: &[Field],
        table: &TokenStream,
        owner: &str,
    ) -> syn::Result<Vec<TokenStream>> {
        rust_fields
            .iter()
            .enumerate()
            .map(|(index, rust_field)| {
                let member = match &rust_field.ident {
                    Some(ident) => syn::Member::Named(ident.clone()),
                    None => syn::Member::Unnamed(index.into()),
                };
                match fields
                    .iter()
                    .find(|field| field.member.as_ref() == Some(&member))
                {
                    Some(field) => {
                        self.read_field(field, table, &format!("{owner}.{}", field.name))
                    }
                    None => Ok(quote!(::core::default::Default::default())),
                }
            })
            .collect()
    }

    /// The value of a table's field.
    fn read_field(
        &self,
        field: &Field,
        table: &TokenStream,
        place: &str,
    ) -> syn::Result<TokenStream> {
        let voffset = field.voffset();
        let raw = match &field.flat {
            FlatType::Scalar(scalar) | FlatType::Enum(_, scalar) => {
                let tipe = scalar_type(*scalar);
                let default = scalar_default(*scalar);
                quote!(#table.scalar::<#tipe>(#voffset, #default)?)
            }
            FlatType::String => quote!(#table.string(#voffset)?),
            FlatType::Bytes => quote!(#table.bytes(#voffset)?),
            FlatType::Table(_) => quote!(#table.table(#voffset)?),
            FlatType::Struct(name) => {
                let size = proc_macro2::Literal::usize_unsuffixed(self.struct_layout(name)?.size);
                quote!(#table.structure(#voffset, #size)?)
            }
            FlatType::Union(_) => {
                let type_voffset = field.type_voffset();
                quote!(#table.union(#type_voffset, #voffset)?)
            }
            FlatType::Vector(_) => quote!(#table.vector(#voffset)?),
        };
        self.read_value(&field.mapped, &raw, place)
    }

    /// The Rust value of `raw` – a scalar, or an `Option` of a string,
    /// bytes, a table, a union or a vector as the field gives it.
    fn read_value(
        &self,
        mapped: &Mapped,
        raw: &TokenStream,
        place: &str,
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let present = quote!(#raw.ok_or_else(|| #flat::FlatError::missing(#place))?);
        Ok(match mapped {
            Mapped::Scalar { width, .. } => match width {
                Width::Exact => quote!(#raw),
                Width::Usize => quote!(#flat::narrow::<usize, u64>(#raw, #place)?),
                Width::Isize => quote!(#flat::narrow::<isize, i64>(#raw, #place)?),
            },
            Mapped::Enum { ident, .. } => {
                let path = self.path_of(ident)?;
                quote!(<#path as #flat::ReadFlat<FieldKey>>::read_flat(#raw)?)
            }
            Mapped::Table { ident } | Mapped::Struct { ident } | Mapped::Union { ident } => {
                let path = self.path_of(ident)?;
                quote!(<#path as #flat::ReadFlat<FieldKey>>::read_flat(#present)?)
            }
            Mapped::Text(text) => match text {
                Text::String => quote!(::std::string::String::from(#present)),
                Text::BoxStr => quote!(::std::boxed::Box::<str>::from(#present)),
                Text::Cow => {
                    quote!(::std::borrow::Cow::Owned(::std::string::String::from(#present)))
                }
                Text::Str => return Err(unreadable(place)),
            },
            Mapped::Bytes(seq) => match seq {
                Seq::Array { .. } => quote!(#flat::byte_array(#present, #place)?),
                Seq::BoxSlice => quote!(::std::boxed::Box::<[u8]>::from(#present)),
                Seq::Slice => return Err(unreadable(place)),
                _ => quote!(#present.to_vec()),
            },
            Mapped::Uuid => quote!(
                ::core::convert::TryFrom::try_from(#present.to_vec()).map_err(|_| {
                    #flat::FlatError::Malformed(::std::format!("`{}` is no UUID", #place))
                })?
            ),
            Mapped::Unit => quote!({
                let _ = #raw;
            }),
            Mapped::Newtype { ident, inner } => {
                let inner = self.read_value(inner, raw, place)?;
                self.build_newtype(ident, &inner)?
            }
            Mapped::Indirect { via, inner } => {
                let inner = self.read_value(inner, raw, place)?;
                match via {
                    Indirection::Box => quote!(::std::boxed::Box::new(#inner)),
                    Indirection::Arc => quote!(::std::sync::Arc::new(#inner)),
                    Indirection::Rc => quote!(::std::rc::Rc::new(#inner)),
                    Indirection::Cow => quote!(::std::borrow::Cow::Owned(#inner)),
                    Indirection::Ref => return Err(unreadable(place)),
                }
            }
            Mapped::Option { inner, wrapper } => {
                let item = self.fresh("item");
                let inner = match wrapper {
                    None => {
                        self.read_value(inner, &quote!(::core::option::Option::Some(#item)), place)?
                    }
                    Some(wrapper) => {
                        let field = self.table_fields(wrapper)?.first().ok_or_else(|| {
                            problem(format!("the wrapper `{wrapper}` holds no value"))
                        })?;
                        self.read_field(field, &quote!(#item), place)?
                    }
                };
                quote!(match #raw {
                    ::core::option::Option::Some(#item) => ::core::option::Option::Some(#inner),
                    ::core::option::Option::None => ::core::option::Option::None,
                })
            }
            Mapped::Seq { seq, inner, entry } => {
                let item = self.fresh("item");
                let block = matches!((entry, inner.flat()), (None, Some(FlatType::Struct(_))));
                let (elements, element) = match entry {
                    Some(entry) => {
                        let field = self.table_fields(entry)?.first().ok_or_else(|| {
                            problem(format!("the entry `{entry}` holds no value"))
                        })?;
                        (
                            quote!(tables()),
                            self.read_field(field, &quote!(#item), place)?,
                        )
                    }
                    None => match inner.flat() {
                        Some(FlatType::Scalar(scalar) | FlatType::Enum(_, scalar)) => {
                            let tipe = scalar_type(scalar);
                            (
                                quote!(scalars::<#tipe>()),
                                self.read_value(inner, &quote!(#item), place)?,
                            )
                        }
                        Some(FlatType::Struct(name)) => {
                            let size = proc_macro2::Literal::usize_unsuffixed(
                                self.struct_layout(&name)?.size,
                            );
                            (
                                quote!(structs(#size)),
                                self.read_value(
                                    inner,
                                    &quote!(::core::option::Option::Some(#item)),
                                    place,
                                )?,
                            )
                        }
                        Some(FlatType::String) => (
                            quote!(strings()),
                            self.read_value(
                                inner,
                                &quote!(::core::option::Option::Some(#item)),
                                place,
                            )?,
                        ),
                        Some(FlatType::Table(_)) => (
                            quote!(tables()),
                            self.read_value(
                                inner,
                                &quote!(::core::option::Option::Some(#item)),
                                place,
                            )?,
                        ),
                        _ => return Err(problem(format!("`{place}` holds what no vector holds"))),
                    },
                };
                let collected = quote!(#present
                .#elements?
                .into_iter()
                .map(|#item| -> ::core::result::Result<_, #flat::FlatError> {
                    let element = #element;
                    ::core::result::Result::Ok(element)
                }));
                match seq {
                    Seq::Array { .. } => quote!(#flat::array_of(
                        #collected.collect::<::core::result::Result<::std::vec::Vec<_>, #flat::FlatError>>()?,
                        #place,
                    )?),
                    Seq::BoxSlice => quote!(#collected
                        .collect::<::core::result::Result<::std::vec::Vec<_>, #flat::FlatError>>()?
                        .into_boxed_slice()),
                    Seq::Slice => return Err(unreadable(place)),
                    // A vector of structs is read into a vector of its
                    // length, made once.
                    Seq::Vec if block => quote!(#flat::read_all(#collected)?),
                    _ => {
                        quote!(#collected.collect::<::core::result::Result<_, #flat::FlatError>>()?)
                    }
                }
            }
            Mapped::Map { entry, .. } => {
                let item = self.fresh("entry");
                let fields = self.table_fields(entry)?;
                let [key, value] = fields else {
                    return Err(problem(format!("the entry `{entry}` is no key and value")));
                };
                let key = self.read_field(key, &quote!(#item), place)?;
                let value = self.read_field(value, &quote!(#item), place)?;
                quote!(#present
                    .tables()?
                    .into_iter()
                    .map(|#item| -> ::core::result::Result<_, #flat::FlatError> {
                        ::core::result::Result::Ok((#key, #value))
                    })
                    .collect::<::core::result::Result<_, #flat::FlatError>>()?)
            }
            Mapped::Tuple { name, .. } => {
                let table = self.fresh("tuple");
                let values = self
                    .table_fields(name)?
                    .iter()
                    .map(|field| self.read_field(field, &quote!(#table), place))
                    .collect::<syn::Result<Vec<_>>>()?;
                quote!({
                    let #table = #present;
                    (#(#values,)*)
                })
            }
            Mapped::Absent => {
                return Err(problem(format!("`{place}` holds a type without values")));
            }
            // The schema refuses one in what a shell sends.
            Mapped::Worded { ident, .. } => {
                return Err(problem(format!(
                    "`{place}` holds `{ident}`, marked `#[amboss::worded]`: no shell sends one"
                )));
            }
        })
    }

    /// A newtype built from its read inner value.
    fn build_newtype(&self, ident: &Ident, inner: &TokenStream) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let name = ident.to_string();
        let item = self
            .find_struct(&name)
            .ok_or_else(|| problem(format!("no struct `{name}`")))?;
        let path = self.path_of(ident)?;
        if let Some(constructor) = shell_constructor(item)? {
            return Ok(quote!(
                #flat::ShellBuilt::<#path>::shell_built(#path::#constructor(#inner), #name)?
            ));
        }
        if is_plain_data(item) {
            Ok(quote!(#path(#inner)))
        } else {
            Err(constructor_missing(item))
        }
    }

    fn read_union(
        &self,
        crossing: &CrossingType,
        path: &TokenStream,
        members: &[UnionMember],
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let item = self
            .find_enum(&crossing.name)
            .ok_or_else(|| problem(format!("no enum `{}`", crossing.name)))?;
        let name = &crossing.name;
        let mut arms = Vec::new();
        for (index, member) in members.iter().enumerate() {
            let variant = item
                .variants
                .iter()
                .find(|variant| variant.ident == member.variant)
                .ok_or_else(|| problem(format!("`{name}` has no variant `{}`", member.variant)))?;
            let tag = u8::try_from(index + 1)
                .map_err(|_| problem(format!("`{name}` has too many variants")))?;
            let fields = self.table_fields(&member.table)?;
            let owner = format!("{name}::{}", member.variant);
            let values = self.read_fields(&variant.fields, fields, &quote!(union.table), &owner)?;
            let variant_path = {
                let variant_ident = &variant.ident;
                quote!(#path::#variant_ident)
            };
            let built = build(&variant_path, &variant.fields, &values);
            arms.push(quote!(#tag => ::core::result::Result::Ok(#built),));
        }
        Ok(quote!(match union.tag {
            #(#arms)*
            tag => ::core::result::Result::Err(#flat::FlatError::unknown_variant(#name, u16::from(tag))),
        }))
    }

    fn read_enum(
        &self,
        crossing: &CrossingType,
        path: &TokenStream,
        variants: &[String],
    ) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let name = &crossing.name;
        let arms = variants.iter().enumerate().map(|(index, variant)| {
            let variant = Ident::new(variant, Span::call_site());
            let value = proc_macro2::Literal::usize_unsuffixed(index);
            quote!(#value => ::core::result::Result::Ok(#path::#variant),)
        });
        Ok(quote!(match value {
            #(#arms)*
            other => ::core::result::Result::Err(#flat::FlatError::unknown_variant(#name, u16::from(other))),
        }))
    }

    /// `Events::from_flat` (or `Queries::from_flat`): the event a shell
    /// emitted, an `EventMessage` naming one model's command (a
    /// `QueryMessage`'s query).
    fn calls_from_flat(&self, models: &[ModelRoots], kind: CallKind) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let (word, message_word, message, umbrella, field, message_field) = match kind {
            CallKind::Command => (
                "Command",
                "Event",
                EVENT_MESSAGE,
                quote!(Events),
                "command",
                "event",
            ),
            CallKind::Query => (
                "Query",
                "Query",
                QUERY_MESSAGE,
                quote!(Queries),
                "query",
                "query",
            ),
        };
        let doc = match kind {
            CallKind::Command => "The event a shell emitted, from its bytes: an `EventMessage`.",
            CallKind::Query => "The shell's query from its bytes, a `QueryMessage`.",
        };
        let callers: Vec<&ModelRoots> = models
            .iter()
            .filter(|model| match kind {
                CallKind::Command => !model.commands.is_empty(),
                CallKind::Query => !model.queries.is_empty(),
            })
            .collect();
        if callers.is_empty() {
            let reason = format!("the app takes no {field} from a shell");
            return Ok(quote! {
                impl #umbrella {
                    #[doc = #doc]
                    pub fn from_flat(bytes: &[u8]) -> ::core::result::Result<Self, ProcessingError> {
                        let _ = bytes;
                        ::core::result::Result::Err(ProcessingError::Malformed {
                            reason: ::std::string::String::from(#reason),
                        })
                    }
                }
            });
        }
        let message_place = format!("{message}.{message_field}");
        let mut model_arms = Vec::new();
        for (model_index, model) in callers.iter().enumerate() {
            let model_tag = u8::try_from(model_index + 1)
                .map_err(|_| problem(format!("more than 255 models take a {field}")))?;
            let union_name = format!("{}{word}", model.model);
            let members = self.union_members(&union_name)?;
            let calls = match kind {
                CallKind::Command => &model.commands,
                CallKind::Query => &model.queries,
            };
            let rust_enum = format_ident!("{}{word}", model.model);
            let mut call_arms = Vec::new();
            for (index, (call, member)) in calls.iter().zip(members).enumerate() {
                let tag = u8::try_from(index + 1)
                    .map_err(|_| problem(format!("`{union_name}` has too many variants")))?;
                let fields = self.table_fields(&member.table)?;
                let variant = pascal_ident(&call.name);
                let values = call
                    .params
                    .iter()
                    .map(|(name, _)| {
                        let place = format!("{}::{}.{}", model.model, call.name, unraw(name));
                        match fields.iter().find(|field| field.name == unraw(name)) {
                            Some(field) => {
                                let value = self.read_field(field, &quote!(call.table), &place)?;
                                Ok(quote!(#flat::read_at(#place, || {
                                    let value = #value;
                                    ::core::result::Result::Ok(value)
                                })?))
                            }
                            None => Ok(quote!(::core::default::Default::default())),
                        }
                    })
                    .collect::<syn::Result<Vec<_>>>()?;
                let built = if values.is_empty() {
                    quote!(#rust_enum::#variant)
                } else {
                    quote!(#rust_enum::#variant(#(#values),*))
                };
                call_arms.push(quote!(#tag => #umbrella::from(#built),));
            }
            let model_place = format!("{message_word}_{}.{field}", model.model);
            model_arms.push(quote!(#model_tag => {
                let call = model
                    .table
                    .union(4, 6)?
                    .ok_or_else(|| #flat::FlatError::missing(#model_place))?;
                match call.tag {
                    #(#call_arms)*
                    tag => {
                        return ::core::result::Result::Err(
                            #flat::FlatError::unknown_variant(#union_name, u16::from(tag)).into(),
                        );
                    }
                }
            }));
        }
        Ok(quote! {
            impl #umbrella {
                #[doc = #doc]
                pub fn from_flat(bytes: &[u8]) -> ::core::result::Result<Self, ProcessingError> {
                    let buffer = #flat::FlatBuffer::new(bytes);
                    let message = buffer.root()?;
                    let model = message
                        .union(4, 6)?
                        .ok_or_else(|| #flat::FlatError::missing(#message_place))?;
                    ::core::result::Result::Ok(match model.tag {
                        #(#model_arms)*
                        tag => {
                            return ::core::result::Result::Err(
                                #flat::FlatError::unknown_variant(#message_word, u16::from(tag)).into(),
                            );
                        }
                    })
                }
            }
        })
    }

    /// `ViewsQuery::from_flat`: the view a shell pulls, by its kind
    /// (`ViewKind as u16`) and the bytes of its arguments – a
    /// `ViewArgs_<View>`, none for a view without parameters. Nothing for
    /// an app without views.
    fn views_from_flat(&self, views: &[ViewRoot]) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if views.is_empty() {
            return Ok(TokenStream::new());
        }
        let mut arms = Vec::new();
        for view in views {
            let variant = pascal_ident(&view.name);
            let name = view.name.to_string();
            let built = if view.params.is_empty() {
                quote!({
                    #flat::no_arguments(args, #name)?;
                    ViewsQuery::#variant
                })
            } else {
                let fields = self.table_fields(&view_args_table(&view.name))?;
                let values = view
                    .params
                    .iter()
                    .map(|(param, _)| {
                        let place = format!("Views::{}.{}", view.name, unraw(param));
                        match fields.iter().find(|field| field.name == unraw(param)) {
                            Some(field) => {
                                let value = self.read_field(field, &quote!(table), &place)?;
                                Ok(quote!(#flat::read_at(#place, || {
                                    let value = #value;
                                    ::core::result::Result::Ok(value)
                                })?))
                            }
                            None => Ok(quote!(::core::default::Default::default())),
                        }
                    })
                    .collect::<syn::Result<Vec<_>>>()?;
                quote!({
                    let buffer = #flat::FlatBuffer::new(args);
                    let table = buffer.root()?;
                    ViewsQuery::#variant(#(#values),*)
                })
            };
            arms.push(quote!(ViewKind::#variant => #built,));
        }
        Ok(quote! {
            impl ViewsQuery {
                /// The view a shell pulls: its kind (`ViewKind as u16`) and the
                /// bytes of its arguments – a `ViewArgs_<View>`, none for a view
                /// without parameters.
                pub fn from_flat(
                    kind: u16,
                    args: &[u8],
                ) -> ::core::result::Result<Self, ProcessingError> {
                    let view = ViewKind::from_u16(kind).ok_or_else(|| ProcessingError::Malformed {
                        reason: ::std::format!("no view is of the kind {kind}"),
                    })?;
                    ::core::result::Result::Ok(match view {
                        #(#arms)*
                    })
                }
            }
        })
    }
}

impl Flat<'_> {
    /// `open_from_flat`: what a shell opens the app with, from its bytes –
    /// an `OpenMessage { open }`. Nothing for an app without a type marked
    /// `#[amboss::shell_open]`.
    /// `open_views_from_flat`: the views a shell names at its open, from
    /// the bytes of its `OpenViews`; no bytes name none.
    fn open_views_from_flat(&self, open_views: bool) -> syn::Result<TokenStream> {
        let flat = flat_path();
        if !open_views {
            return Ok(TokenStream::new());
        }
        let place = format!("{OPEN_VIEWS}.views");
        let field = self
            .table_fields(OPEN_VIEWS)?
            .iter()
            .find(|field| field.name == "views")
            .ok_or_else(|| problem(format!("`{OPEN_VIEWS}` holds no views")))?;
        let value = self.read_field(field, &quote!(message), &place)?;
        Ok(quote! {
            /// The views a shell names at its open, from its bytes – an
            /// `OpenViews`, which a typed layer's `ShellOpen.views` writes –,
            /// each by its kind and the bytes of its arguments, in the order
            /// named; no bytes name none. A malformed buffer is
            /// `ProcessingError::Malformed`.
            pub fn open_views_from_flat(
                bytes: &[u8],
            ) -> ::core::result::Result<::std::vec::Vec<OpenView>, ProcessingError> {
                if bytes.is_empty() {
                    return ::core::result::Result::Ok(::std::vec::Vec::new());
                }
                let buffer = #flat::FlatBuffer::new(bytes);
                let message = buffer.root()?;
                let views = #flat::read_at(#place, || {
                    let value = #value;
                    ::core::result::Result::Ok(value)
                })?;
                ::core::result::Result::Ok(views)
            }
        })
    }

    fn open_from_flat(&self, open: Option<&syn::Type>) -> syn::Result<TokenStream> {
        let flat = flat_path();
        let Some(open) = open else {
            return Ok(TokenStream::new());
        };
        let ident = match open {
            syn::Type::Path(path) => path.path.get_ident(),
            _ => None,
        }
        .ok_or_else(|| problem("the open message is no type of the crate's".to_string()))?;
        let path = self.path_of(ident)?;
        let place = format!("{OPEN_MESSAGE}.open");
        let field = self
            .table_fields(OPEN_MESSAGE)?
            .iter()
            .find(|field| field.name == "open")
            .ok_or_else(|| {
                problem(format!(
                    "`{ident}` is marked `#[amboss::shell_open]`, but holds no value a shell \
                     could send"
                ))
            })?;
        let value = self.read_field(field, &quote!(message), &place)?;
        Ok(quote! {
            /// What a shell opens the app with, from its bytes – an
            /// `OpenMessage`, which a typed layer's `ShellOpen` writes –: the
            /// type marked `#[amboss::shell_open]`. A malformed buffer is
            /// `ProcessingError::Malformed`, a value its type's validating
            /// function refuses `ProcessingError::RefusedArgument`, named at
            /// `OpenMessage.open`.
            pub fn open_from_flat(bytes: &[u8]) -> ::core::result::Result<#path, ProcessingError> {
                let buffer = #flat::FlatBuffer::new(bytes);
                let message = buffer.root()?;
                let open = #flat::read_at(#place, || {
                    let value = #value;
                    ::core::result::Result::Ok(value)
                })?;
                ::core::result::Result::Ok(open)
            }
        })
    }
}

/// The validating function a received struct names
/// (`#[amboss::validated(by = try_new)]`).
fn shell_constructor(item: &ItemStruct) -> syn::Result<Option<Ident>> {
    let mut found = None;
    for attr in item.attrs.iter().filter(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|s| s.ident == "validated")
    }) {
        if matches!(attr.meta, syn::Meta::Path(_)) {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("by") {
                found = Some(meta.value()?.parse::<Ident>()?);
                Ok(())
            } else {
                Err(meta.error("`validated` takes `by = <function>`"))
            }
        })?;
    }
    Ok(found)
}

/// Whether a received struct is built from its fields: they are all `pub` –
/// plain data, no invariant to keep. A field `pub(crate)` or private keeps
/// one: the struct is built by its validating constructor.
fn is_plain_data(item: &ItemStruct) -> bool {
    item.fields
        .iter()
        .all(|field| matches!(field.vis, Visibility::Public(_)))
}

/// The refusal of a received struct that keeps an invariant and names no
/// validating function.
fn constructor_missing(item: &ItemStruct) -> syn::Error {
    let name = item.ident.to_string();
    problem(format!(
        "a shell sends `{name}`, whose fields are not all `pub`: name the function that \
         validates it, `#[amboss::validated(by = …)]` – it takes the fields' values in their \
         order and returns `{name}` or `Result<{name}, E>`, `E: Display`"
    ))
}

/// A struct or a variant built from its values in field order.
fn build(path: &TokenStream, fields: &Fields, values: &[TokenStream]) -> TokenStream {
    match fields {
        Fields::Named(named) => {
            let names = named.named.iter().filter_map(|field| field.ident.as_ref());
            quote!(#path { #(#names: #values,)* })
        }
        Fields::Unnamed(_) => quote!(#path(#(#values),*)),
        Fields::Unit => quote!(#path),
    }
}

/// The schema types holding a worded value (`#[amboss::worded]`): a table
/// with a field that holds one, or holds a type that does – an entry's, a
/// wrapper's, a variant's table among them –, and a union with such a
/// member.
fn holding_worded(schema: &Schema) -> BTreeSet<String> {
    let mut holding = BTreeSet::new();
    loop {
        let before = holding.len();
        for crossing in &schema.types {
            let holds = match &crossing.shape {
                Shape::Table(fields) => fields.iter().any(|field| {
                    field.mapped.worded().is_some()
                        || field.flat.names().iter().any(|name| holding.contains(name))
                }),
                Shape::Union(members) => {
                    members.iter().any(|member| holding.contains(&member.table))
                }
                Shape::Struct(_) | Shape::Enum { .. } => false,
            };
            if holds {
                holding.insert(crossing.name.clone());
            }
        }
        if holding.len() == before {
            return holding;
        }
    }
}

/// The `Phrasing` method of a worded type: its name in snake case
/// (`Notice` → `notice`), a raw identifier where that is a keyword.
fn phrasing_method(ident: &Ident) -> syn::Result<Ident> {
    let snake = SnakeCaseIdent::from(PascalCaseIdent::from(ident.clone())).to_string();
    match syn::parse_str::<Ident>(&snake) {
        Ok(method) => Ok(method),
        Err(_) => syn::parse_str::<Ident>(&format!("r#{snake}")).map_err(|_| {
            problem(format!(
                "`{ident}` is marked `#[amboss::worded]`, and its `Phrasing` method would be \
                 `{snake}`, which Rust takes for itself: rename the type"
            ))
        }),
    }
}

/// The push of a prepared field (`name`) into its table's slot.
fn push(field: &Field, name: &Ident) -> TokenStream {
    let flat = flat_path();
    let voffset = field.voffset();
    let optional = field.mapped.is_optional();
    match &field.flat {
        FlatType::Struct(_) if optional => {
            quote!(if let ::core::option::Option::Some(bytes) = #name {
                #flat::push_struct(fbb, #voffset, bytes);
            })
        }
        FlatType::Struct(_) => quote!(#flat::push_struct(fbb, #voffset, #name);),
        FlatType::Scalar(scalar) | FlatType::Enum(_, scalar) => {
            let tipe = scalar_type(*scalar);
            let default = scalar_default(*scalar);
            quote!(fbb.push_slot::<#tipe>(#voffset, #name, #default);)
        }
        FlatType::Union(_) => {
            let type_voffset = field.type_voffset();
            let push = quote! {
                fbb.push_slot::<u8>(#type_voffset, union.tag, 0);
                fbb.push_slot_always(#voffset, union.value);
            };
            if optional {
                quote!(if let ::core::option::Option::Some(union) = #name { #push })
            } else {
                quote!({ let union = #name; #push })
            }
        }
        _ if optional => quote!(if let ::core::option::Option::Some(offset) = #name {
            fbb.push_slot_always(#voffset, offset);
        }),
        _ => quote!(fbb.push_slot_always(#voffset, #name);),
    }
}

fn scalar_type(scalar: Scalar) -> TokenStream {
    let ident = Ident::new(scalar.rust(), Span::call_site());
    ident.to_token_stream()
}

fn scalar_default(scalar: Scalar) -> TokenStream {
    match scalar {
        Scalar::Bool => quote!(false),
        Scalar::F32 | Scalar::F64 => quote!(0.0),
        _ => quote!(0),
    }
}

/// `add_book` as the generated enums name its variant: `AddBook`.
fn pascal_ident(name: &Ident) -> Ident {
    PascalCaseIdent::from(SnakeCaseIdent::from(name.clone())).into()
}

fn unraw(ident: &Ident) -> String {
    let name = ident.to_string();
    name.strip_prefix("r#").map(str::to_string).unwrap_or(name)
}

fn unreadable(place: &str) -> syn::Error {
    problem(format!(
        "`{place}` borrows (`&str`, `&[T]`, `&T`): a value a shell sends is owned"
    ))
}

/// Every refusal at once: a type's problem does not hide another's.
fn combine(refused: &mut Option<syn::Error>, error: syn::Error) {
    match refused {
        Some(refused) => refused.combine(error),
        None => *refused = Some(error),
    }
}

fn problem(message: String) -> syn::Error {
    syn::Error::new(Span::call_site(), message)
}
