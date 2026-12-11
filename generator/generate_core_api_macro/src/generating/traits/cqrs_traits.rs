use proc_macro2::TokenStream;
use quote::quote;
use syn::{ItemTrait, parse_quote};

/// Marks a domain model. Its parameter is the key the fields `Persisted`
/// hands out are behind: only `FieldKey` implements the sealed
/// supertrait, so `impl DomainModel for M {}` is the one way to write it.
pub(crate) fn get_domain_model_trait() -> ItemTrait {
    parse_quote! {
        ///marker traits for code generation
        pub trait DomainModel<K = FieldKey>:
            std::marker::Sized + Default + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<'de> + amboss_sealed::Keyed<K>
        {}
    }
}

/// The key to the models' fields: what `Persisted` hands out of a model
/// (`amboss_fields(key)`, `amboss_fields_mut(key)`) asks for it. Its
/// field is private, so only this module and the modules in it – the
/// generated dispatch, views and SQL code – make one; the models'
/// modules, siblings of it, do not.
pub(crate) fn get_field_key() -> TokenStream {
    quote! {
        /// The key to the models' fields, made only by the generated code.
        pub struct FieldKey {
            _sealed: (),
        }
        mod amboss_sealed {
            /// Implemented for the key only: a model is a `DomainModel`
            /// of no other key.
            pub trait Keyed<K> {}
            impl<T> Keyed<super::FieldKey> for T {}
        }
    }
}
pub(crate) fn get_event_trait() -> ItemTrait {
    parse_quote! {
        ///marker traits for code generation
        pub trait Event:
            std::marker::Sized + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<'de>
        {
            fn process<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<EventOutcome, ProcessingError>;
        }
    }
}
pub(crate) fn get_query_trait() -> ItemTrait {
    parse_quote! {
        pub trait Query:
            std::marker::Sized + std::fmt::Debug + serde::Serialize + for<'de> serde::Deserialize<'de>
        {
            fn process<Capabilities: runtime_api::AppCapabilities>(
                self,
                app_state: &AppState,
                capabilities: &Capabilities,
            ) -> Result<QueryOutcome, ProcessingError>;
        }
    }
}
