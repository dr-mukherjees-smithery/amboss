//! `#[field]` parameters: a command, a query or a view borrows the fields it
//! needs instead of a whole model – `#[field] name: &mut T` (its own model's
//! field `name`), `#[field(OtherModel.name)] alias: &T` (another model's).
//! The dispatch hands each in out of its model's guard; what is borrowed
//! `&mut` counts as changed once a command returns `Ok`.
//!
//! The attribute is no macro: `#[amboss_generator::model]` on the model's
//! `impl` block and `#[amboss_generator::view]` on a view function take it
//! off the parameters, the generators read it from the source file.

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use quote::format_ident;
use syn::{Attribute, Meta, Type};

use crate::generating::cqrs_data::{ArgSource, CqrsSig, FieldBorrow, Receiver};
use crate::parsing::basic_parsing::ParsedModel;

/// The parameter attribute's name.
pub const FIELD: &str = "field";

/// Whether `attr` is a `#[field]` / `#[field(…)]` mark.
pub fn is_field_mark(attr: &Attribute) -> bool {
    attr.path().is_ident(FIELD)
}

/// Where a parameter comes from: a `#[field]` mark makes it a field of a
/// model, any other borrow is told apart by its type (a model, a
/// capability, the job's run), and every owned parameter is the event's.
/// `own_model`: the model whose function it is, none for a view.
pub(crate) fn arg_source(
    pat_type: &syn::PatType,
    own_model: Option<&PascalCaseIdent>,
) -> syn::Result<ArgSource> {
    let marks: Vec<&Attribute> = pat_type
        .attrs
        .iter()
        .filter(|attr| is_field_mark(attr))
        .collect();
    match marks.as_slice() {
        [] if is_borrowed(&pat_type.ty) => Ok(ArgSource::ByType),
        [] => Ok(ArgSource::Event),
        [mark] => field_borrow(mark, pat_type, own_model).map(ArgSource::Field),
        [_, second, ..] => Err(syn::Error::new_spanned(
            second,
            "a parameter borrows one field: one `#[field]` mark",
        )),
    }
}

fn is_borrowed(ty: &Type) -> bool {
    match ty {
        Type::Reference(_) => true,
        Type::Paren(paren) => is_borrowed(&paren.elem),
        Type::Group(group) => is_borrowed(&group.elem),
        _ => false,
    }
}

fn field_borrow(
    mark: &Attribute,
    pat_type: &syn::PatType,
    own_model: Option<&PascalCaseIdent>,
) -> syn::Result<FieldBorrow> {
    let syn::Pat::Ident(param) = &*pat_type.pat else {
        return Err(syn::Error::new_spanned(
            &pat_type.pat,
            "a `#[field]` parameter is a plain name",
        ));
    };
    let param = &param.ident;
    let Type::Reference(reference) = &*pat_type.ty else {
        return Err(syn::Error::new_spanned(
            &pat_type.ty,
            format!(
                "`#[field]` parameter `{param}` borrows its field: `&T` to read it, `&mut T` to change it"
            ),
        ));
    };
    let mutable = reference.mutability.is_some();
    match &mark.meta {
        Meta::Path(_) => {
            let Some(own_model) = own_model else {
                return Err(syn::Error::new_spanned(
                    mark,
                    format!(
                        "a view has no model of its own: `{param}` names the model of its field – `#[field(Model.{param})]`"
                    ),
                ));
            };
            Ok(FieldBorrow {
                model: format_ident!("{}", own_model.to_string()),
                field: param.clone(),
                mutable,
            })
        }
        Meta::List(_) => mark
            .parse_args_with(|input: syn::parse::ParseStream| {
                let model: syn::Ident = input.parse()?;
                input.parse::<syn::Token![.]>()?;
                let field: syn::Ident = input.parse()?;
                Ok(FieldBorrow {
                    model,
                    field,
                    mutable,
                })
            })
            .map_err(|_| field_mark_shape(mark, param)),
        Meta::NameValue(_) => Err(field_mark_shape(mark, param)),
    }
}

fn field_mark_shape(mark: &Attribute, param: &syn::Ident) -> syn::Error {
    syn::Error::new_spanned(
        mark,
        format!(
            "`{param}`: `#[field]` borrows the own model's field of the parameter's name, \
             `#[field(Model.field)]` a field of the model named"
        ),
    )
}

/// `#[amboss_generator::model]` on a model's `impl` block: takes the
/// `#[field]` marks off its functions' parameters – Rust allows no other
/// attribute there – and nothing else.
pub fn model_impl(
    args: proc_macro2::TokenStream,
    item: proc_macro2::TokenStream,
) -> syn::Result<proc_macro2::TokenStream> {
    no_arguments(&args, "model")?;
    let mut block: syn::ItemImpl = syn::parse2(item)?;
    block.items.iter_mut().for_each(|item| {
        if let syn::ImplItem::Fn(function) = item {
            strip_field_marks(&mut function.sig);
        }
    });
    Ok(quote::quote!(#block))
}

/// `#[amboss_generator::view]` on a view function: takes the `#[field]`
/// marks off its parameters, and nothing else.
pub fn view_impl(
    args: proc_macro2::TokenStream,
    item: proc_macro2::TokenStream,
) -> syn::Result<proc_macro2::TokenStream> {
    no_arguments(&args, "view")?;
    let mut function: syn::ItemFn = syn::parse2(item)?;
    strip_field_marks(&mut function.sig);
    Ok(quote::quote!(#function))
}

fn no_arguments(args: &proc_macro2::TokenStream, mark: &str) -> syn::Result<()> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(syn::Error::new_spanned(
            args,
            format!("`#[amboss_generator::{mark}]` takes nothing"),
        ))
    }
}

fn strip_field_marks(signature: &mut syn::Signature) {
    signature.inputs.iter_mut().for_each(|input| {
        if let syn::FnArg::Typed(typed) = input {
            typed.attrs.retain(|attr| !is_field_mark(attr));
        }
    });
}

/// One function whose `#[field]` parameters are checked: how messages name
/// it, its own model (none for a view) and its signature.
struct Checked<'a> {
    name: String,
    own_model: Option<String>,
    signature: &'a CqrsSig,
}

/// Every `#[field]` parameter of the models' commands and queries and of the
/// views names a model of the app and a field of it, at most once per
/// function – and a function takes a model whole (`&self`, `&mut self`,
/// `&Model`, `&mut Model`) or fields of it, never both: the borrows must not
/// overlap.
///
/// # Errors
/// One error per offending parameter, all of them combined.
pub fn check_field_params(models: &[ParsedModel], views: &[CqrsSig]) -> syn::Result<()> {
    let checked = models
        .iter()
        .flat_map(|model| {
            model
                .cqrs_commands
                .iter()
                .chain(&model.cqrs_queries)
                .map(move |cqrs| Checked {
                    name: format!("{}::{}", model.ident, cqrs.signature().fn_ident),
                    own_model: Some(model.ident.to_string()),
                    signature: cqrs.signature(),
                })
        })
        .chain(views.iter().map(|view| Checked {
            name: format!("view `{}`", view.fn_ident),
            own_model: None,
            signature: view,
        }));
    checked
        .flat_map(|function| check_function(models, &function))
        .reduce(|mut combined, error| {
            combined.combine(error);
            combined
        })
        .map_or(Ok(()), Err)
}

fn check_function(models: &[ParsedModel], function: &Checked) -> Vec<syn::Error> {
    let name = &function.name;
    let model_names = || {
        models
            .iter()
            .map(|model| model.ident.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    // The models taken whole, by the receiver or by type.
    let whole: Vec<(String, String)> = function
        .own_model
        .iter()
        .filter(|_| function.signature.receiver != Receiver::None)
        .map(|own| (own.clone(), "self".to_string()))
        .chain(function.signature.input.iter().filter_map(|arg| {
            borrowed_model(&arg.tipe)
                .filter(|_| matches!(arg.source, ArgSource::ByType))
                .filter(|named| models.iter().any(|model| model.ident.to_string() == *named))
                .map(|named| (named, arg.ident.to_string()))
        }))
        .collect();
    let mut seen: Vec<(String, String, String)> = Vec::new();
    let mut errors = Vec::new();
    for arg in &function.signature.input {
        let Some(field) = arg.field() else { continue };
        let param = &arg.ident;
        let (model_name, field_name) = (field.model.to_string(), field.field.to_string());
        let at = |message: String| syn::Error::new(field.field.span(), message);
        let Some(model) = models
            .iter()
            .find(|model| model.ident.to_string() == model_name)
        else {
            errors.push(at(format!(
                "`{name}`, parameter `{param}`: `#[field({model_name}.{field_name})]` names \
                 `{model_name}`, no model of this app – the models: {}",
                model_names()
            )));
            continue;
        };
        if !model
            .fields
            .iter()
            .any(|known| known.ident == field_name.as_str())
        {
            let fields = model
                .fields
                .iter()
                .map(|known| known.ident.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            errors.push(at(format!(
                "`{name}`, parameter `{param}`: `{model_name}` has no field `{field_name}` – its \
                 fields: {fields}"
            )));
            continue;
        }
        if let Some((_, _, first)) = seen
            .iter()
            .find(|(model, field, _)| *model == model_name && *field == field_name)
        {
            errors.push(at(format!(
                "`{name}` borrows `{model_name}.{field_name}` twice, as `{first}` and as \
                 `{param}`: one parameter per field"
            )));
            continue;
        }
        if let Some((_, by)) = whole.iter().find(|(model, _)| *model == model_name) {
            errors.push(at(format!(
                "`{name}` borrows `{model_name}` whole (`{by}`) and its field `{field_name}` \
                 (`{param}`): take the fields it needs or the model, not both"
            )));
            continue;
        }
        seen.push((model_name, field_name, param.to_string()));
    }
    errors
}

/// The name of the type a borrow names (`&Model`, `&mut Model`).
fn borrowed_model(ty: &Type) -> Option<String> {
    match ty {
        Type::Reference(reference) => match &*reference.elem {
            Type::Path(path) => path
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string()),
            _ => None,
        },
        Type::Paren(paren) => borrowed_model(&paren.elem),
        Type::Group(group) => borrowed_model(&group.elem),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};
    use pretty_assertions::assert_eq;
    use syn::parse_quote;

    use super::*;
    use crate::generating::cqrs_data::{Arg, Cqrs};
    use crate::parsing::basic_parsing::{parse_domains, parse_models};
    use crate::parsing::parse_cqrs_impl::get_cqrs_fns_inputs;

    const TALLY: &str = r#"
        #[derive(Default, amboss_generator::Model)]
        pub struct TallyModel {
            #[persist]
            pub tallies: Vec<u32>,
            #[ephemeral]
            pub primed: bool,
        }
        pub enum TallyModelProcessingError { Refused }
        #[amboss_generator::model]
        impl TallyModel {
            pub fn count(#[field] tallies: &mut Vec<u32>, key: u32) -> Result<EventOutcome, TallyModelProcessingError> { todo!() }
            pub fn tallies(&self) -> Result<Vec<u32>, TallyModelProcessingError> { todo!() }
        }
    "#;

    const SHELF: &str = r#"
        #[derive(Default, amboss_generator::Model)]
        pub struct ShelfModel {
            #[persist]
            pub books: Vec<String>,
        }
        pub enum ShelfModelProcessingError { Refused }
        impl ShelfModel {
            pub fn shelve(&mut self) -> Result<EventOutcome, ShelfModelProcessingError> { todo!() }
        }
    "#;

    fn models(tally: &str) -> syn::Result<Vec<ParsedModel>> {
        let files = [SHELF, tally].map(|source| ParsedFile {
            base_path: parse_quote!(crate::domain::model),
            source_code: SourceCodeString(source.to_string()),
        });
        parse_models(&parse_domains(&files))
    }

    /// `TALLY` with `count`'s parameters as given.
    fn with_count(params: &str) -> String {
        TALLY.replace("#[field] tallies: &mut Vec<u32>, key: u32", params)
    }

    fn refusal(params: &str) -> String {
        let models = models(&with_count(params)).expect("the models parse");
        check_field_params(&models, &[])
            .expect_err("the parameters are refused")
            .to_string()
    }

    fn inputs(signature: syn::Signature) -> syn::Result<Vec<Arg>> {
        get_cqrs_fns_inputs(
            &signature.inputs,
            Some(&PascalCaseIdent::from("TallyModel")),
        )
    }

    // Scenario: a command takes its own model's field `&mut`, another
    // model's field `&` under a name of its own, a capability and a value:
    // the fields are fields (model, field, whether `&mut`), the capability
    // is told by its type, the value is the event's.
    #[test]
    fn a_field_parameter_names_its_model_and_field() {
        let args = inputs(parse_quote! {
            fn count(
                #[field] tallies: &mut Vec<u32>,
                #[field(ShelfModel.books)] shelved: &Vec<String>,
                clock: &impl ClockEffects,
                key: u32,
            )
        })
        .expect("the parameters parse");
        assert_eq!(
            args.iter()
                .map(|arg| arg.source.clone())
                .collect::<Vec<_>>(),
            vec![
                ArgSource::Field(FieldBorrow {
                    model: format_ident!("TallyModel"),
                    field: format_ident!("tallies"),
                    mutable: true,
                }),
                ArgSource::Field(FieldBorrow {
                    model: format_ident!("ShelfModel"),
                    field: format_ident!("books"),
                    mutable: false,
                }),
                ArgSource::ByType,
                ArgSource::Event,
            ]
        );
        assert_eq!(
            args.iter().map(Arg::is_event_arg).collect::<Vec<_>>(),
            [false, false, false, true]
        );
    }

    // Scenario: a `#[field]` parameter taken by value, one marked twice and
    // one whose mark is no `Model.field` are refused where they stand.
    #[test]
    fn a_malformed_field_parameter_is_refused() {
        for (signature, message) in [
            (
                parse_quote!(fn count(#[field] tallies: Vec<u32>)),
                "borrows its field: `&T` to read it, `&mut T` to change it",
            ),
            (
                parse_quote!(fn count(#[field] #[field] tallies: &Vec<u32>)),
                "one `#[field]` mark",
            ),
            (
                parse_quote!(fn count(#[field(ShelfModel)] tallies: &Vec<u32>)),
                "`#[field(Model.field)]` a field of the model named",
            ),
            (
                parse_quote!(fn count(#[field = "books"] tallies: &Vec<u32>)),
                "`#[field(Model.field)]` a field of the model named",
            ),
        ] {
            let refused = inputs(signature).expect_err("refused").to_string();
            assert!(refused.contains(message), "{refused}");
        }
    }

    // Scenario: a view's bare `#[field]` names no model – a view has none of
    // its own.
    #[test]
    fn a_view_names_the_model_of_its_field() {
        let signature: syn::Signature = parse_quote!(fn shelf(#[field] books: &Vec<String>));
        let refused = get_cqrs_fns_inputs(&signature.inputs, None)
            .expect_err("refused")
            .to_string();
        assert!(
            refused.contains("a view has no model of its own: `books` names the model of its field – `#[field(Model.books)]`"),
            "{refused}"
        );
    }

    // Scenario: the fixture's command borrows its own model's field: the
    // check lets it pass.
    #[test]
    fn a_known_field_passes() {
        let models = models(TALLY).expect("the models parse");
        assert!(check_field_params(&models, &[]).is_ok());
        let Cqrs::CqrsCommand(count) = &models[1].cqrs_commands[0] else {
            panic!("`count` is a command")
        };
        assert_eq!(count.receiver, Receiver::None);
    }

    // Scenario: the model's attribute takes the `#[field]` marks off every
    // function of its block and leaves everything else – the function's own
    // attributes, a parameter's other attributes; the view's attribute the
    // same for its function.
    #[test]
    fn the_attributes_take_off_the_field_marks_only() {
        let stripped = model_impl(
            quote::quote!(),
            quote::quote! {
                impl TallyModel {
                    #[amboss_generator::internal]
                    pub fn count(#[field] tallies: &mut Vec<u32>, #[allow(unused)] #[field(ShelfModel.books)] books: &Vec<String>, key: u32) {}
                }
            },
        )
        .expect("an impl block");
        assert_eq!(
            stripped.to_string(),
            quote::quote! {
                impl TallyModel {
                    #[amboss_generator::internal]
                    pub fn count(tallies: &mut Vec<u32>, #[allow(unused)] books: &Vec<String>, key: u32) {}
                }
            }
            .to_string()
        );
        let view = view_impl(
            quote::quote!(),
            quote::quote!(
                pub fn shelf(#[field(ShelfModel.books)] books: &Vec<String>) -> usize {
                    books.len()
                }
            ),
        )
        .expect("a function");
        assert_eq!(
            view.to_string(),
            quote::quote!(
                pub fn shelf(books: &Vec<String>) -> usize {
                    books.len()
                }
            )
            .to_string()
        );
        assert!(model_impl(quote::quote!(fields), quote::quote!(impl TallyModel {})).is_err());
    }

    // Scenario: a parameter names a field its model does not have.
    #[test]
    fn an_unknown_field_is_refused() {
        assert!(
            refusal("#[field] counts: &mut Vec<u32>")
                .contains("`TallyModel::count`, parameter `counts`: `TallyModel` has no field `counts` – its fields: tallies, primed"),
        );
        assert!(
            refusal("#[field(ShelfModel.titles)] titles: &Vec<String>")
                .contains("`ShelfModel` has no field `titles` – its fields: books"),
        );
    }

    // Scenario: a parameter names a model the app does not have.
    #[test]
    fn an_unknown_model_is_refused() {
        let refused = refusal("#[field(BookModel.books)] books: &Vec<String>");
        assert!(
            refused.contains("`TallyModel::count`, parameter `books`: `#[field(BookModel.books)]` names `BookModel`, no model of this app – the models: ShelfModel, TallyModel"),
            "{refused}"
        );
    }

    // Scenario: a field borrowed twice, and a model borrowed whole and by a
    // field – by its receiver or as another model's `&Model` – overlap:
    // refused.
    #[test]
    fn overlapping_borrows_are_refused() {
        assert!(
            refusal(
                "#[field] tallies: &mut Vec<u32>, #[field(TallyModel.tallies)] again: &Vec<u32>"
            )
            .contains("borrows `TallyModel.tallies` twice, as `tallies` and as `again`")
        );
        assert!(
            refusal("&self, #[field] tallies: &Vec<u32>").contains(
                "borrows `TallyModel` whole (`self`) and its field `tallies` (`tallies`)"
            )
        );
        assert!(
            refusal("shelf: &mut ShelfModel, #[field(ShelfModel.books)] books: &Vec<String>")
                .contains("borrows `ShelfModel` whole (`shelf`) and its field `books` (`books`)")
        );
    }
}
