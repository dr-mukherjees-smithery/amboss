use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent;
use proc_macro2::Span;
use syn::File;
use syn::FnArg;
use syn::ImplItemFn;
use syn::Visibility;
use syn::punctuated::Punctuated;
use syn::token::Comma;

use parse_rust_file_macro::parsing::extract_type::get_path;

use crate::generating::cqrs_data::{Arg, Cqrs, CqrsSig, Receiver};
use crate::parsing::field_params::arg_source;

/// Collects the CQRS API of a domain model: every `pub fn` of its top-level
/// `impl` blocks. `pub(crate)` and private fns are helpers and are never
/// inspected.
///
/// # Errors
/// A `pub fn` that is neither a command (`Result<EventOutcome, <Err>>`) nor a
/// query (`Result<_, <Err>>`), one taking its model by value, a query that
/// borrows something `&mut`, a malformed `#[field]` parameter, or a model
/// without a single command / query.
///
/// @returns tuple (CQRS Commands, CQRS Queries)
pub fn get_cqrs_functions(
    domain_model_ident: &PascalCaseIdent,
    processing_error_ident: &PascalCaseIdent,
    ast: &File,
) -> syn::Result<(Vec<Cqrs>, Vec<Cqrs>)> {
    let (cqrs_fns, offenders): (Vec<_>, Vec<_>) = ast
        .items
        .iter()
        // Filter for the impl domain model struct
        .filter_map(|item| match item {
            syn::Item::Impl(item_impl)
                if (PascalCaseIdent::try_from(&item_impl.self_ty).ok()?).to_string()
                    == domain_model_ident.to_string() =>
            {
                Some(item_impl)
            }
            _ => None,
        })
        // only `pub fn` items are API candidates
        .flat_map(|domain_model_impl| &domain_model_impl.items)
        .filter_map(|item| match item {
            syn::ImplItem::Fn(impl_item_fn)
                if matches!(impl_item_fn.vis, Visibility::Public(_)) =>
            {
                Some(impl_item_fn)
            }
            _ => None,
        })
        .map(|function| (function, classify_cqrs_fn(function, processing_error_ident)))
        .partition(|(_, classified)| classified.is_some());

    if let Some(error) = offenders
        .into_iter()
        .map(|(function, _)| {
            not_a_cqrs_fn_error(domain_model_ident, processing_error_ident, function)
        })
        .reduce(|mut combined, error| {
            combined.combine(error);
            combined
        })
    {
        return Err(error);
    }

    let (classified, errors): (Vec<_>, Vec<_>) = cqrs_fns
        .into_iter()
        .filter_map(|(function, classified)| classified.map(|kind| (function, kind)))
        .map(|(function, kind)| cqrs_of(domain_model_ident, function, kind))
        .partition(Result::is_ok);
    if let Some(error) = errors
        .into_iter()
        .filter_map(Result::err)
        .reduce(|mut combined, error| {
            combined.combine(error);
            combined
        })
    {
        return Err(error);
    }

    let (mut cqrs_commands, mut cqrs_queries): (Vec<Cqrs>, Vec<Cqrs>) = classified
        .into_iter()
        .filter_map(Result::ok)
        .partition(|cqrs| matches!(cqrs, Cqrs::CqrsCommand(_)));
    if cqrs_commands.is_empty() && cqrs_queries.is_empty() {
        return Err(no_cqrs_fn_error(domain_model_ident, processing_error_ident));
    }
    // sort the retrieved functions by function name (=ident)
    cqrs_commands.sort_by_key(|function| function.signature().fn_ident.clone());
    cqrs_queries.sort_by_key(|function| function.signature().fn_ident.clone());
    Ok((cqrs_commands, cqrs_queries))
}

/// What a `pub fn` of a model is, by its result.
#[derive(Debug, Clone)]
enum CqrsKind {
    Command(syn::Type),
    Query(syn::Type),
}

/// `Result<EventOutcome, <Err>>` is a command, any other `Result<_, <Err>>`
/// a query; every other signature is not part of the CQRS API.
fn classify_cqrs_fn(
    function: &ImplItemFn,
    processing_error_ident: &PascalCaseIdent,
) -> Option<CqrsKind> {
    let output_type = match &function.sig.output {
        syn::ReturnType::Type(_, tipe) => get_path(tipe).ok()?,
        syn::ReturnType::Default => return None,
    };
    // filter for Result<_>
    let result_tipe = output_type.segments.last()?;
    if result_tipe.ident != "Result" {
        return None;
    }
    // get Result<left, right> — and nothing else
    let mut inner_tipes = match &result_tipe.arguments {
        syn::PathArguments::AngleBracketed(arguments) => arguments.args.iter(),
        _ => return None,
    };
    let left = inner_tipes.next()?;
    let right = inner_tipes.next()?;
    if inner_tipes.next().is_some() {
        return None;
    }
    // filter for Result<_, ProcessingError>
    let syn::GenericArgument::Type(error_tipe) = right else {
        return None;
    };
    if !PascalCaseIdent::try_from(error_tipe).is_ok_and(|ident| &ident == processing_error_ident) {
        return None;
    }
    let syn::GenericArgument::Type(output) = left else {
        return None;
    };
    // Result<EventOutcome, _> is a command – `EventOutcome<F>` too, an
    // outcome of a declared follow-up type –, everything else a query
    if is_event_outcome(output) {
        Some(CqrsKind::Command(output.clone()))
    } else {
        Some(CqrsKind::Query(output.clone()))
    }
}

/// `EventOutcome`, any path to it, with or without its follow-up type.
fn is_event_outcome(output: &syn::Type) -> bool {
    matches!(output, syn::Type::Path(path)
        if path.qself.is_none()
            && path.path.segments.last().is_some_and(|last| last.ident == "EventOutcome"))
}

/// A classified function's signature: its receiver and its arguments, each
/// with its source. A command may take any receiver – or none –, a query
/// borrows nothing `&mut`; neither takes its model by value.
fn cqrs_of(
    domain_model_ident: &PascalCaseIdent,
    function: &ImplItemFn,
    kind: CqrsKind,
) -> syn::Result<Cqrs> {
    let fn_ident = &function.sig.ident;
    let receiver = receiver_of(&function.sig).ok_or_else(|| {
        syn::Error::new_spanned(
            &function.sig,
            format!(
                "`{domain_model_ident}::{fn_ident}` takes its model by value: a command or a query \
borrows its model – `&mut self`, `&self` – or only the fields it needs (`#[field]` parameters), \
or nothing of it.",
            ),
        )
    })?;
    let input = get_cqrs_fns_inputs(&function.sig.inputs, Some(domain_model_ident))?;
    match kind {
        CqrsKind::Command(output) => Ok(Cqrs::CqrsCommand(CqrsSig {
            fn_ident: fn_ident.clone().into(),
            receiver,
            input,
            output,
        })),
        CqrsKind::Query(output) => {
            let writes = receiver == Receiver::RefMut
                || input
                    .iter()
                    .any(|arg| arg.field().is_some_and(|field| field.mutable));
            if writes {
                return Err(syn::Error::new_spanned(
                    &function.sig,
                    format!(
                        "`{domain_model_ident}::{fn_ident}` is a query – it does not return an `EventOutcome` – \
but borrows `&mut`: a query only reads – `&self`, `&` fields. If it changes the model it is a command."
                    ),
                ));
            }
            Ok(Cqrs::CqrsQuery(CqrsSig {
                fn_ident: fn_ident.clone().into(),
                receiver,
                input,
                output,
            }))
        }
    }
}

/// `&mut self`, `&self` or no receiver; `None` for a model taken by value.
pub(crate) fn receiver_of(sig: &syn::Signature) -> Option<Receiver> {
    match sig.receiver() {
        None => Some(Receiver::None),
        Some(receiver) => match (&receiver.reference, &receiver.mutability) {
            (Some(_), Some(_)) => Some(Receiver::RefMut),
            (Some(_), None) => Some(Receiver::Ref),
            (None, _) => None,
        },
    }
}

fn not_a_cqrs_fn_error(
    domain_model_ident: &PascalCaseIdent,
    processing_error_ident: &PascalCaseIdent,
    function: &ImplItemFn,
) -> syn::Error {
    syn::Error::new_spanned(
        &function.sig,
        format!(
            "`{domain_model_ident}::{fn_ident}` is `pub` but neither a command \
(`Result<EventOutcome, {processing_error_ident}>`) nor a query (`Result<_, {processing_error_ident}>`). \
On a domain model only commands and queries are `pub`: make helpers `pub(crate)` or fix the signature.",
            fn_ident = function.sig.ident,
        ),
    )
}

fn no_cqrs_fn_error(
    domain_model_ident: &PascalCaseIdent,
    processing_error_ident: &PascalCaseIdent,
) -> syn::Error {
    syn::Error::new(
        Span::call_site(),
        format!(
            "no `pub fn` command or query found on `{domain_model_ident}`. Commands are \
`pub fn …(&mut self, …) -> Result<EventOutcome, {processing_error_ident}>`, queries \
`pub fn …(&self, …) -> Result<_, {processing_error_ident}>`; `pub(crate)` and private fns are helpers, never API.",
        ),
    )
}

/// extracts the signature of passed functions,
/// returning the name, type and source of the arguments
/// e.g.: foo(name: String, age: usize) => [(name, String), (age, usize)]
/// `own_model` is the model whose function it is – a bare `#[field]` names
/// its field; a view has none.
pub(crate) fn get_cqrs_fns_inputs(
    cqrs_fn_inputs: &Punctuated<FnArg, Comma>,
    own_model: Option<&PascalCaseIdent>,
) -> syn::Result<Vec<Arg>> {
    cqrs_fn_inputs
        .iter()
        .filter_map(|arg| match arg {
            syn::FnArg::Typed(pat_type) => Some(pat_type),
            syn::FnArg::Receiver(_) => None,
        })
        .map(|pat_type| {
            let ident = match &*pat_type.pat {
                syn::Pat::Ident(pat_ident) => SnakeCaseIdent::from(pat_ident.ident.clone()),
                _ => {
                    return Err(syn::Error::new_spanned(
                        &pat_type.pat,
                        "a parameter of a command, a query or a view is a plain name",
                    ));
                }
            };
            Ok(Arg {
                ident,
                tipe: *pat_type.ty.to_owned(),
                source: arg_source(pat_type, own_model)?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use quote::format_ident;
    use syn::{ItemImpl, parse_quote};

    use crate::{
        generating::cqrs_data::{Arg, ArgSource, Cqrs, CqrsSig, Receiver},
        parsing::parse_cqrs_impl::{get_cqrs_fns_inputs, get_cqrs_functions},
    };

    const CODE: &str = r#"
            impl NotMyModel {
                pub(crate) fn fake(
                    &self,
                    todo_pos: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    let model_lock = Self::get_model_lock(app_state);
                    let items = &mut model_lock.blocking_write().items;
                    if todo_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(todo_pos))
                    } else {
                        items.remove(todo_pos - 1);
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(
                            model_lock.clone(),
                        )])
                    }
                }
            }
            impl MyGoodDomainModel {
                pub(crate) fn wrong_fn_error_type(
                    &self,
                    todo_pos: usize,
                ) -> Result<EventOutcome, MyWrongError> {
                    let model_lock = Self::get_model_lock(app_state);
                    let items = &mut model_lock.blocking_write().items;
                    if todo_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(todo_pos))
                    } else {
                        items.remove(todo_pos - 1);
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(
                            model_lock.clone(),
                        )])
                    }
                }
                pub fn remove_item(
                    &mut self,
                    item_pos: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    let items = &mut self.lock.blocking_write().items;
                    if item_pos > items.len() {
                        Err(MyGoodProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        items.remove(item_pos - 1);
                        Ok(true, vec![MyGoodDomainModelEffect::RenderItems(model_lock.clone())])
                    }
                }
            }
            impl MyGoodDomainModel {
                pub fn get_items_as_string(&self) -> Result<Vec<String>, MyGoodProcessingError> {
                    self.items.iter().map(|item| item.text.clone()).collect()
                }

                pub fn add_item_2_model(
                    &mut self,
                    item: String,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(Item { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
            }

            impl MyGoodDomainModel {
                pub fn add_item(
                    &mut self,
                    item: String,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(DomainItem { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }
                pub fn arguments_have_option_and_collections(
                    &mut self,
                    option: Option<usize>,
                    vec_arg: Vec<String>,
                    hash_set_arg: HashSet<String>,
                    hash_map_arg: HashMap<String>,
                    priority: usize,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock
                    .blocking_write()
                    .items
                    .push(DomainItem { text: item });
                    Ok((true, vec![ItemListEffect::RenderItemList(self.clone())]))
                }

                pub fn command_clean_list(
                    &mut self,
                ) -> Result<EventOutcome, MyGoodProcessingError> {
                    self.lock.blocking_write().items.clear();
                    Ok((true, vec![MyGoodDomainModelEffect::RenderItems(self.clone())]))
                }
                pub fn all_items(
                    &self,
                ) -> Result<Vec<MyGoodModel>, MyGoodProcessingError> {
                    Ok(vec![MyGoodDomainModelEffect::RenderItems(self.clone())])
                }
                pub fn query_get_item(
                    &self,
                    item_pos: usize,
                ) -> Result<MyGoodModel, MyGoodProcessingError> {
                    let items = &self.lock.blocking_read().items;
                    if item_pos > items.len() {
                        Err(ItemListProcessingError::ItemDoesNotExist(item_pos))
                    } else {
                        let item = &items[item_pos - 1];
                        Ok(vec![MyGoodDomainModelEffect::RenderItems(item.clone())])
                   }
                }
            }
        "#;

    #[test]
    fn get_cqrs_fns_test() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let (cqrs_commands, cqrs_queries) = get_cqrs_functions(
            &format_ident!("MyGoodDomainModel").into(),
            &format_ident!("MyGoodProcessingError").into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");

        let expected_cqrs_commands = vec![
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "add_item".into(),
                receiver: Receiver::RefMut,
                input: vec![
                    Arg {
                        ident: "item".into(),
                        tipe: parse_quote!(String),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "priority".into(),
                        tipe: parse_quote!(usize),
                        source: ArgSource::Event,
                    },
                ],
                output: parse_quote!(EventOutcome),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "add_item_2_model".into(),
                receiver: Receiver::RefMut,
                input: vec![
                    Arg {
                        ident: "item".into(),
                        tipe: parse_quote!(String),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "priority".into(),
                        tipe: parse_quote!(usize),
                        source: ArgSource::Event,
                    },
                ],
                output: parse_quote!(EventOutcome),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "arguments_have_option_and_collections".into(),
                receiver: Receiver::RefMut,
                input: vec![
                    Arg {
                        ident: "option".into(),
                        tipe: parse_quote!(Option<usize>),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "vec_arg".into(),
                        tipe: parse_quote!(Vec<String>),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "hash_set_arg".into(),
                        tipe: parse_quote!(HashSet<String>),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "hash_map_arg".into(),
                        tipe: parse_quote!(HashMap<String>),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "priority".into(),
                        tipe: parse_quote!(usize),
                        source: ArgSource::Event,
                    },
                ],
                output: parse_quote!(EventOutcome),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "command_clean_list".into(),
                receiver: Receiver::RefMut,
                input: vec![],
                output: parse_quote!(EventOutcome),
            }),
            Cqrs::CqrsCommand(CqrsSig {
                fn_ident: "remove_item".into(),
                receiver: Receiver::RefMut,
                input: vec![Arg {
                    ident: "item_pos".into(),
                    tipe: parse_quote!(usize),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(EventOutcome),
            }),
        ];

        let expected_cqrs_queries = vec![
            Cqrs::CqrsQuery(CqrsSig {
                fn_ident: "all_items".into(),
                receiver: Receiver::Ref,
                input: vec![],
                output: parse_quote!(Vec<MyGoodModel>),
            }),
            Cqrs::CqrsQuery(CqrsSig {
                fn_ident: "get_items_as_string".into(),
                receiver: Receiver::Ref,
                input: vec![],
                output: parse_quote!(Vec<String>),
            }),
            Cqrs::CqrsQuery(CqrsSig {
                fn_ident: "query_get_item".into(),
                receiver: Receiver::Ref,
                input: vec![Arg {
                    ident: "item_pos".into(),
                    tipe: parse_quote!(usize),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(MyGoodModel),
            }),
        ];

        assert_eq!(expected_cqrs_commands, cqrs_commands);
        assert_eq!(expected_cqrs_queries, cqrs_queries);
    }

    // Scenario: helpers on the model — `pub(crate)` or private — are never
    // part of the API, whatever their signature (even the borrowed param a
    // query may not have).
    #[test]
    fn pub_crate_and_private_fns_are_never_cqrs() {
        let ast = syn::parse_file(
            r#"
            impl MyGoodDomainModel {
                pub(crate) fn crate_helper(&mut self) -> Result<EventOutcome, MyGoodProcessingError> {
                    unimplemented!()
                }
                fn private_helper(&self, text: &str) -> Result<usize, MyGoodProcessingError> {
                    unimplemented!()
                }
                pub fn the_query(&self) -> Result<usize, MyGoodProcessingError> {
                    unimplemented!()
                }
            }
        "#,
        )
        .expect("test oracle should be parsable");
        let (cqrs_commands, cqrs_queries) = get_cqrs_functions(
            &format_ident!("MyGoodDomainModel").into(),
            &format_ident!("MyGoodProcessingError").into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");
        assert!(cqrs_commands.is_empty());
        assert_eq!(
            vec!["the_query"],
            cqrs_queries
                .iter()
                .map(|cqrs| cqrs.signature().fn_ident.to_string())
                .collect::<Vec<String>>()
        );
    }

    // Scenario: a command returning an outcome of its declared follow-up
    // type (`EventOutcome<…FollowUps>`, by any path) is a command, as one
    // returning `EventOutcome`; a query's result that only holds the name
    // is not.
    #[test]
    fn an_outcome_of_a_follow_up_type_is_a_command() {
        let ast = syn::parse_file(
            r#"
            impl MyGoodDomainModel {
                pub fn typed(&mut self) -> Result<EventOutcome<MyGoodDomainModelTypedFollowUps>, MyGoodProcessingError> {
                    unimplemented!()
                }
                pub fn by_path(&mut self) -> Result<crate::EventOutcome, MyGoodProcessingError> {
                    unimplemented!()
                }
                pub fn outcomes(&self) -> Result<Vec<EventOutcome>, MyGoodProcessingError> {
                    unimplemented!()
                }
            }
        "#,
        )
        .expect("test oracle should be parsable");
        let (cqrs_commands, cqrs_queries) = get_cqrs_functions(
            &format_ident!("MyGoodDomainModel").into(),
            &format_ident!("MyGoodProcessingError").into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");
        let names = |cqrs: &[Cqrs]| -> Vec<String> {
            cqrs.iter()
                .map(|cqrs| cqrs.signature().fn_ident.to_string())
                .collect()
        };
        assert_eq!(names(&cqrs_commands), ["by_path", "typed"]);
        assert_eq!(names(&cqrs_queries), ["outcomes"]);
    }

    // Scenario: a `pub fn` that is neither a command nor a query is a
    // compile error — every offender of the model in one error.
    #[test]
    fn pub_fn_with_non_cqrs_signature_is_an_error() {
        let ast = syn::parse_file(
            r#"
            impl MyGoodDomainModel {
                pub fn helper(&self) -> Vec<String> {
                    unimplemented!()
                }
                pub fn wrong_error(&mut self) -> Result<EventOutcome, OtherError> {
                    unimplemented!()
                }
                pub fn the_query(&self) -> Result<usize, MyGoodProcessingError> {
                    unimplemented!()
                }
            }
        "#,
        )
        .expect("test oracle should be parsable");
        let error = get_cqrs_functions(
            &format_ident!("MyGoodDomainModel").into(),
            &format_ident!("MyGoodProcessingError").into(),
            &ast,
        )
        .expect_err("pub helpers are rejected");
        let messages: Vec<String> = error.into_iter().map(|error| error.to_string()).collect();
        assert_eq!(2, messages.len());
        assert!(messages[0].contains("`MyGoodDomainModel::helper` is `pub` but neither a command"));
        assert!(
            messages[1].contains("`MyGoodDomainModel::wrong_error` is `pub` but neither a command")
        );
    }

    // Scenario: a command borrows its model `&mut self`, `&self`, by its
    // fields or not at all – each legal, with its receiver; one taking its
    // model by value is refused, as is a query borrowing `&mut` – itself or
    // a field.
    #[test]
    fn a_command_borrows_its_model_and_a_query_only_reads() {
        let ast = |body: &str| {
            syn::parse_file(&format!("impl MyGoodDomainModel {{ {body} }}"))
                .expect("test oracle should be parsable")
        };
        let functions = |body: &str| {
            get_cqrs_functions(
                &format_ident!("MyGoodDomainModel").into(),
                &format_ident!("MyGoodProcessingError").into(),
                &ast(body),
            )
        };
        let (commands, queries) = functions(
            r#"
                pub fn changes(&mut self) -> Result<EventOutcome, MyGoodProcessingError> { unimplemented!() }
                pub fn reads_only(&self) -> Result<EventOutcome, MyGoodProcessingError> { unimplemented!() }
                pub fn borrows_nothing(text: String) -> Result<EventOutcome, MyGoodProcessingError> { unimplemented!() }
                pub fn the_query(&self) -> Result<usize, MyGoodProcessingError> { unimplemented!() }
            "#,
        )
        .expect("every receiver is a command's");
        let receivers: Vec<(String, Receiver)> = commands
            .iter()
            .chain(&queries)
            .map(|cqrs| {
                (
                    cqrs.signature().fn_ident.to_string(),
                    cqrs.signature().receiver,
                )
            })
            .collect();
        assert_eq!(
            receivers,
            [
                ("borrows_nothing".to_string(), Receiver::None),
                ("changes".to_string(), Receiver::RefMut),
                ("reads_only".to_string(), Receiver::Ref),
                ("the_query".to_string(), Receiver::Ref),
            ]
        );
        let error = functions(
            r#"
                pub fn consumes(self) -> Result<EventOutcome, MyGoodProcessingError> { unimplemented!() }
                pub fn the_query(&mut self) -> Result<usize, MyGoodProcessingError> { unimplemented!() }
                pub fn counts(#[field] items: &mut Vec<u32>) -> Result<usize, MyGoodProcessingError> { unimplemented!() }
            "#,
        )
        .expect_err("refused");
        let messages: Vec<String> = error.into_iter().map(|error| error.to_string()).collect();
        assert_eq!(3, messages.len(), "{messages:?}");
        assert!(messages[0].contains("`MyGoodDomainModel::consumes` takes its model by value"));
        assert!(messages[1].contains("`MyGoodDomainModel::the_query` is a query"));
        assert!(messages[2].contains("`MyGoodDomainModel::counts` is a query"));
    }

    // Scenario: a model without a single `pub fn` command / query is a
    // compile error naming the model.
    #[test]
    fn model_without_pub_cqrs_fns_is_an_error() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");
        let error = get_cqrs_functions(
            &format_ident!("SomeModel").into(),
            &format_ident!("SomeModelError").into(),
            &ast,
        )
        .expect_err("SomeModel has no impl block");
        assert!(
            error
                .to_string()
                .contains("no `pub fn` command or query found on `SomeModel`")
        );
    }

    #[test]
    fn print_found_fns() {
        let ast = syn::parse_file(CODE).expect("test oracle should be parsable");

        let result = get_cqrs_functions(
            &format_ident!("MyGoodDomainModel").into(),
            &format_ident!("MyGoodProcessingError").into(),
            &ast,
        )
        .expect("test oracle has cqrs fns");
        assert_eq!(
            vec![
                "add_item",
                "add_item_2_model",
                "arguments_have_option_and_collections",
                "command_clean_list",
                "remove_item",
                "all_items",
                "get_items_as_string",
                "query_get_item",
            ],
            result
                .0
                .iter()
                .chain(&result.1)
                .map(|fns| fns.signature().fn_ident.to_string())
                .collect::<Vec<String>>()
        );
    }
    #[test]
    fn test_get_cqrs_fns_input() {
        let impl_input: ItemImpl = parse_quote! {
            impl MyStruct {
                pub fn hash_set_option_parameters (hashset_option_argument: HashSet<Option<String>>){
                    unimplemented!()
                }
                pub fn hash_map_parameters (hashmap_argument: HashMap<String, usize>){
                    unimplemented!()
                }
                pub fn normal_and_hash_set_parameters (string_argument: String, hashset_argument: HashSet<String>){
                    unimplemented!()
                }
                pub fn hash_set_parameters (hashset_argument: HashSet<String>){
                    unimplemented!()
                }
                pub fn vec_parameters (vec_argument: Vec<String>){
                    unimplemented!()
                }
                pub fn normal_parameters (string_argument: String){
                    unimplemented!()
                }
            }
        };
        let actual: Vec<CqrsSig> = impl_input
            .items
            .iter()
            .filter_map(|item| match item {
                syn::ImplItem::Fn(item_fn) => Some(CqrsSig {
                    fn_ident: item_fn.sig.ident.clone().into(),
                    receiver: Receiver::None,
                    input: get_cqrs_fns_inputs(&item_fn.sig.inputs, None)
                        .expect("plain parameters"),
                    output: parse_quote!(()),
                }),
                _ => None,
            })
            .collect();

        let expected: Vec<CqrsSig> = vec![
            CqrsSig {
                fn_ident: "hash_set_option_parameters".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: "hashset_option_argument".into(),
                    tipe: parse_quote!(HashSet<Option<String>>),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(()),
            },
            CqrsSig {
                fn_ident: "hash_map_parameters".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: "hashmap_argument".into(),
                    tipe: parse_quote!(HashMap<String, usize>),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(()),
            },
            CqrsSig {
                fn_ident: "normal_and_hash_set_parameters".into(),
                receiver: Receiver::None,
                input: vec![
                    Arg {
                        ident: "string_argument".into(),
                        tipe: parse_quote!(String),
                        source: ArgSource::Event,
                    },
                    Arg {
                        ident: "hashset_argument".into(),
                        tipe: parse_quote!(HashSet<String>),
                        source: ArgSource::Event,
                    },
                ],
                output: parse_quote!(()),
            },
            CqrsSig {
                fn_ident: "hash_set_parameters".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: "hashset_argument".into(),
                    tipe: parse_quote!(HashSet<String>),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(()),
            },
            CqrsSig {
                fn_ident: "vec_parameters".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: "vec_argument".into(),
                    tipe: parse_quote!(Vec<String>),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(()),
            },
            CqrsSig {
                fn_ident: "normal_parameters".into(),
                receiver: Receiver::None,
                input: vec![Arg {
                    ident: "string_argument".into(),
                    tipe: parse_quote!(String),
                    source: ArgSource::Event,
                }],
                output: parse_quote!(()),
            },
        ];

        assert_eq!(expected, actual);
    }
}
