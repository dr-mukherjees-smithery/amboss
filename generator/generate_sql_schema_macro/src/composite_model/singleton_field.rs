//! Singleton unit-only-enum **field** sub-shape: a single field on a
//! composite model whose type is a unit-only enum, persisted as a
//! one-row table (`id = 0` + value column).
//!
//! Naming derives from the field ident:
//! - `media_library_permission_status` → table `media_library_permission`,
//!   column `status`.
//! - Generally: strip trailing `_status` / `_state` from the field to get
//!   the table name; the last snake-case segment becomes the column.
//!
//! The default-on-empty-row value comes from `Enum::default()` — the
//! domain enum must therefore `#[derive(Default)]` and mark one variant
//! with `#[default]`.

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::Ident;

use super::super::TypeRegistry;
use super::super::walker::{model_field, pad_right, type_path_last_ident, unit_only_enum_variants};

pub(super) struct Singleton {
    pub(super) table_name: String,
    pub(super) model_field: Ident,
    pub(super) value_col: String,
    pub(super) enum_ident: Ident,
    pub(super) variants: Vec<String>,
}

impl Singleton {
    pub(super) fn classify(f: &syn::Field, reg: &TypeRegistry) -> Option<Self> {
        let model_field = f.ident.clone()?;
        let variants = unit_only_enum_variants(&f.ty, reg)?;
        let enum_ident_str = type_path_last_ident(&f.ty)?;

        let field_name = model_field.to_string();
        let (table_name, value_col) = derive_table_and_col(&field_name);

        Some(Self {
            table_name,
            model_field,
            value_col,
            enum_ident: Ident::new(&enum_ident_str, Span::call_site()),
            variants,
        })
    }

    pub(super) fn ddl(&self) -> String {
        let vals = self
            .variants
            .iter()
            .map(|v| format!("'{v}'"))
            .collect::<Vec<_>>()
            .join(", ");
        // Name column width: max of "id" (2) and value_col.
        let name_w = "id".len().max(self.value_col.len());
        format!(
            "CREATE TABLE {table} (\n    \
             {id_pad} INTEGER PRIMARY KEY CHECK (id = 0),\n    \
             {col_pad} TEXT    NOT NULL,\n    \
             CHECK ({col} IN ({vals}))\n);",
            table = self.table_name,
            id_pad = pad_right("id", name_w),
            col_pad = pad_right(&self.value_col, name_w),
            col = self.value_col,
            vals = vals,
        )
    }

    pub(super) fn emit_save(&self) -> TokenStream {
        let model_field = model_field(&self.model_field);
        let enum_ident = &self.enum_ident;
        let delete_sql = format!("DELETE FROM {}", self.table_name);
        let insert_sql = format!(
            "INSERT INTO {} (id, {}) VALUES (0, ?1)",
            self.table_name, self.value_col
        );
        let arms: Vec<TokenStream> = self
            .variants
            .iter()
            .map(|vname| {
                let vid = Ident::new(vname, Span::call_site());
                quote!(#enum_ident::#vid => #vname)
            })
            .collect();
        quote! {
            tx.execute(#delete_sql, [])?;
            let __status: &'static str = match &#model_field {
                #(#arms),*
            };
            tx.execute(#insert_sql, ::rusqlite::params![__status])?;
        }
    }

    pub(super) fn emit_load(&self) -> TokenStream {
        let enum_ident = &self.enum_ident;
        let sql = format!(
            "SELECT {} FROM {} WHERE id = 0",
            self.value_col, self.table_name
        );
        let arms: Vec<TokenStream> = self
            .variants
            .iter()
            .map(|vname| {
                let vid = Ident::new(vname, Span::call_site());
                quote!(#vname => #enum_ident::#vid,)
            })
            .collect();

        quote! {
            let mut stmt = tx.prepare(#sql)?;
            let mut rows = stmt.query([])?;
            match rows.next()? {
                // Absent row → Enum::default(). Domain enum must impl Default.
                ::std::option::Option::None => <#enum_ident as ::std::default::Default>::default(),
                ::std::option::Option::Some(row) => {
                    let text: ::std::string::String = row.get(0)?;
                    match text.as_str() {
                        #(#arms)*
                        other => return ::std::result::Result::Err(
                            ::rusqlite::Error::FromSqlConversionFailure(
                                0,
                                ::rusqlite::types::Type::Text,
                                ::std::boxed::Box::new(::std::io::Error::other(
                                    ::std::format!(
                                        "unknown {} variant '{}'",
                                        stringify!(#enum_ident),
                                        other,
                                    )
                                )),
                            )
                        ),
                    }
                }
            }
        }
    }
}

/// Given a field name like `media_library_permission_status`, return
/// `(table_name, value_col)` = `("media_library_permission", "status")`.
/// Strips one of `_status` / `_state` if present; otherwise table = field,
/// column = last snake segment of field.
fn derive_table_and_col(field_name: &str) -> (String, String) {
    for suffix in ["_status", "_state"] {
        if let Some(base) = field_name.strip_suffix(suffix) {
            return (base.to_string(), suffix.trim_start_matches('_').to_string());
        }
    }
    let col = field_name
        .rsplit('_')
        .next()
        .unwrap_or(field_name)
        .to_string();
    (field_name.to_string(), col)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_table_and_col_from_status_suffix() {
        let (t, c) = derive_table_and_col("media_library_permission_status");
        assert_eq!(t, "media_library_permission");
        assert_eq!(c, "status");
    }

    #[test]
    fn derives_table_and_col_from_state_suffix() {
        let (t, c) = derive_table_and_col("connection_state");
        assert_eq!(t, "connection");
        assert_eq!(c, "state");
    }

    #[test]
    fn falls_back_to_last_segment_when_no_known_suffix() {
        let (t, c) = derive_table_and_col("flag_value");
        assert_eq!(t, "flag_value");
        assert_eq!(c, "value");
    }
}
