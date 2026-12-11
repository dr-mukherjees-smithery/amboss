use proc_macro2::Span;
use syn::{Attribute, ItemEnum, Path, Result, punctuated::Punctuated};

pub(crate) fn check_if_enum_derives_attributes(
    enum_item: &ItemEnum,
    required: &[&str],
) -> Result<bool> {
    check_if_attributes_are_derived(&enum_item.attrs, required)
}
pub(crate) fn check_if_attributes_are_derived(
    attrs: &[Attribute],
    required_derive_attributes: &[&str],
) -> Result<bool> {
    let derived_attrs: Vec<Path> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("derive"))
        .flat_map(|attr| {
            attr.parse_args_with(Punctuated::<Path, syn::Token![,]>::parse_terminated)
                .expect("derive attribute should be parseable")
                .clone()
                .into_iter()
        })
        .collect();

    for required_attr in required_derive_attributes {
        if !derived_attrs
            .iter()
            .any(|path| path_is_ident(path, required_attr))
        {
            return Err(syn::Error::new(
                Span::call_site(),
                format!("The enum must #[derive({})]", required_attr),
            ));
        }
    }

    Ok(true)
}

fn path_is_ident(path: &Path, ident: &str) -> bool {
    if path.is_ident(ident) {
        return true;
    }
    path.segments
        .last()
        .map(|segment| segment.ident == ident)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use syn::{ItemEnum, parse_quote};

    use super::check_if_enum_derives_attributes;

    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: Error(\"The enum must #[derive(Debug)]\")"
    )]
    fn enum_doesnt_derive_debug_test() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }
    #[test]
    #[should_panic(
        expected = "called `Result::unwrap()` on an `Err` value: Error(\"The enum must #[derive(Serialize)]\")"
    )]
    fn enum_doesnt_derive_serialize_test() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            #[derive(Debug)]
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }
    #[test]
    fn enum_implements_all_required_derived_attibutes() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            #[derive(Debug, Deserialize, Serialize)]
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }
    #[test]
    fn enum_implements_all_required_derived_attibutes_and_other_attributes() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            #[something]
            #[derive(Debug, Deserialize, Serialize)]
            #[elseattr]
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }
    #[test]
    fn enum_implements_all_required_derived_attibutes_and_other_derives() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            #[derive(Notthething, Debug, Deserialize, Inthemiddle, Serialize, Something)]
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }

    #[test]
    fn enum_implements_required_derives_with_paths() {
        let umbrella_event_enum: ItemEnum = parse_quote! {
            #[derive(Debug, serde::Deserialize, serde::Serialize)]
            pub enum AppEvent{
                SomeOtherVariant,
            }
        };
        assert!(
            check_if_enum_derives_attributes(
                &umbrella_event_enum,
                &["Debug", "Serialize", "Deserialize"],
            )
            .unwrap()
        );
    }
}
