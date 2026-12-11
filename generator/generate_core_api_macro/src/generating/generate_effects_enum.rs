use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use proc_macro2::Ident;
use syn::{ItemEnum, Variant, parse_quote};

use crate::parsing::parse_effects::ParsedEffect;

pub(crate) fn generate_effects_enum(parsed_effects: &[ParsedEffect]) -> ItemEnum {
    let variants: Vec<Variant> = parsed_effects
        .iter()
        .flat_map(|effect_trait| {
            effect_trait.methods.iter().map(|method| {
                let trait_ident = &effect_trait.trait_ident;
                let method_ident: PascalCaseIdent = method.fn_ident.clone().into();
                let variant_ident: Ident =
                    PascalCaseIdent::from(format!("{}{}", trait_ident, method_ident)).into();

                if method.inputs.is_empty() {
                    parse_quote!(#variant_ident)
                } else {
                    let inputs = method.inputs.iter().cloned();
                    parse_quote!(#variant_ident(#(#inputs),*))
                }
            })
        })
        .collect();

    parse_quote! {
        #[derive(Clone, Debug, Serialize, Deserialize)]
        pub enum Effects {
            #(#variants),*
        }
    }
}

#[cfg(test)]
mod tests {
    use quote::{ToTokens, quote};
    use syn::{ItemEnum, parse_quote};

    use super::generate_effects_enum;
    use crate::parsing::parse_effects::{ParsedEffect, ParsedEffectMethod};
    use parse_rust_file_macro::parsing::extract_type::{PascalCaseIdent, SnakeCaseIdent};

    #[test]
    fn generate_empty_effect_enum() {
        let result = generate_effects_enum(&[]);
        let expected: ItemEnum = parse_quote!(
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum Effects {}
        );
        assert_eq!(
            expected.to_token_stream().to_string(),
            result.to_token_stream().to_string()
        );
    }

    #[test]
    fn generate_effect_enum_with_methods() {
        let parsed_effects = vec![ParsedEffect {
            trait_ident: PascalCaseIdent::from("AccountProvisioningEffects"),
            _module_path: parse_quote!(crate::dummy_effects),
            inline: false,
            only_inline: false,
            read: true,
            only_inline_or_read: true,
            methods: vec![
                ParsedEffectMethod {
                    fn_ident: SnakeCaseIdent::from("get_or_create_async_key"),
                    inputs: vec![parse_quote!(String)],
                    ok_type: parse_quote!(String),
                    err_type: parse_quote!(String),
                    _receiver: crate::parsing::parse_effects::EffectMethodReceiver::Ref,
                    is_async: true,
                    mark: crate::parsing::parse_effects::EffectMark::of(
                        crate::parsing::parse_effects::EffectKind::Read,
                    ),
                    by_id_places: Vec::new(),
                },
                ParsedEffectMethod {
                    fn_ident: SnakeCaseIdent::from("delete_async_keypair"),
                    inputs: vec![parse_quote!(String)],
                    ok_type: parse_quote!(String),
                    err_type: parse_quote!(String),
                    _receiver: crate::parsing::parse_effects::EffectMethodReceiver::Ref,
                    is_async: true,
                    mark: crate::parsing::parse_effects::EffectMark::of(
                        crate::parsing::parse_effects::EffectKind::Read,
                    ),
                    by_id_places: Vec::new(),
                },
            ],
        }];

        let result = generate_effects_enum(&parsed_effects);
        let expected = quote! {
            #[derive(Clone, Debug, Serialize, Deserialize)]
            pub enum Effects {
                AccountProvisioningEffectsGetOrCreateAsyncKey(String),
                AccountProvisioningEffectsDeleteAsyncKeypair(String)
            }
        };
        assert_eq!(expected.to_string(), result.to_token_stream().to_string());
    }
}
