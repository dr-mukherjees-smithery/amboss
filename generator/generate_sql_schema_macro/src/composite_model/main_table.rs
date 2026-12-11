//! Main table sub-shape for the composite model.
//!
//! One field on the composite model is a **newtype struct** wrapping
//! `HashMap<K, enum V>`:
//!
//! - `K` is itself a struct with named fields — each field becomes a
//!   column of the composite PK (`(list, serial)` for the tests' `ItemKey`).
//! - `V` is an enum; every variant's payload struct is recursively
//!   flattened into nullable per-variant columns (`kept_name`, …).
//! - A field inside a variant payload whose type IS `K` is auto-skipped —
//!   it is the row's key, reconstructed from the PK on load. A field that
//!   merely shares a component's TYPE is a column of its own: the same type
//!   does not make it the same value (a payload's own `serial: u64`
//!   beside a key of `list: u64, serial: u64` is another number).
//! - Fields of an enum type with unit-only-enum payloads expand to an
//!   `_kind` discriminator column plus
//!   one column per payload-carrying variant.
//!
//! The newtype wrapper may expose derived indices alongside the main
//! HashMap (a second map by another key). The generator
//! reconstructs them by calling a convention-derived method on the
//! newtype during load: `insert_<pascal_to_snake(V)>(value)` — so for
//! `V = Item` the method is `insert_item`.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, Ident, ItemStruct, Type, Variant};

use super::super::TypeRegistry;
use super::super::walker::{
    ColumnSpec, build_of, classify_type, field_of, hashmap_kv, hashset_inner, is_nullable_leaf,
    model_field, named_fields, option_inner, pad_right, pascal_to_snake, type_path_last_ident,
    unit_only_enum_variants, walk_type,
};

// ============================================================================
// Shape
// ============================================================================

pub(super) struct MainTable {
    pub(super) table_name: String,
    pub(super) model_field: Ident,
    pub(super) newtype_ident: Ident,
    pub(super) store_field: Ident,
    pub(super) pk: Vec<PkComponent>,
    pub(super) k_ident: Ident,
    pub(super) kind_col: String,
    pub(super) enum_ident: Ident,
    pub(super) variants: Vec<VariantShape>,
    /// Convention-derived name of the newtype's `insert_<v>` method
    /// (called during load to rebuild derived indices).
    pub(super) insert_method: Ident,
}

pub(super) struct PkComponent {
    pub(super) col: String,
    /// The column's SQL type, as the classifier gave it for `rust_type`.
    pub(super) sql_type: &'static str,
    pub(super) rust_type: Type,
    pub(super) field_ident: Ident,
}

pub(super) struct VariantShape {
    /// Chain from the outer enum variant down to the leaf payload. Each
    /// element is `(enum_ident_at_this_level, variant_ident)`. For a
    /// flat variant `Item::Kept(KeptItem)` the chain has one element.
    /// For a nested case like `Item::Gone(GoneItem::Recoverable(_))` it
    /// has two — the variant becomes its own row-kind in the SQL schema
    /// (`GoneRecoverable`).
    chain: Vec<(Ident, Ident)>,
    kind_str: String,
    /// None for unit variants.
    payload: Option<VariantPayload>,
}

struct VariantPayload {
    struct_ident: Ident,
    field_plans: Vec<FieldPlan>,
    columns: Vec<VariantColumn>,
    /// Child tables for `HashSet<_>` fields on this variant's payload.
    /// Each becomes a side table keyed by the main row's composite PK
    /// with cascade-delete; rows are written after the main row insert.
    child_tables: Vec<ChildSetTable>,
}

struct VariantColumn {
    name: String,
    sql_type: &'static str,
    check_variants: Option<Vec<String>>,
}

/// Side table for a `HashSet<T>` **or** `HashMap<K, unit-enum V>` field
/// inside a variant payload (a `tags: HashSet<Tag>` of `KeptItem`). One
/// row per element/entry, scoped by the main row's composite PK
/// (`list`, `serial`, …) via
/// `ON DELETE CASCADE`.
///
/// For a `HashSet<T>` `value_column` is `None` and the PK is
/// `(parent PK …, element columns)`. For a `HashMap<K, V>` `value_column`
/// is `Some` (`element_columns` describe `K`); the value enum becomes a
/// non-PK `NOT NULL TEXT` column, so the same `K` can map to exactly one
/// `V` — the disjointness invariant is enforced by the PK at the DB layer.
struct ChildSetTable {
    /// SQL table name: the path to the field, joined by `_`.
    table_name: String,
    /// `quote!(payload.<field>)` — used by save to iterate the collection.
    accessor: TokenStream,
    /// `T` in `HashSet<T>`, or `K` in `HashMap<K, V>`.
    element_ty: Type,
    /// Column shapes for `T` / `K`. Multi-field structs flatten; primitive
    /// / newtype leaves collapse to one column named after the type.
    element_columns: Vec<ChildSetElementColumn>,
    /// `Some` when the field is a `HashMap<K, unit-enum V>`: the value
    /// enum stored as one non-PK TEXT column. `None` for `HashSet<T>`.
    value_column: Option<ChildMapValueColumn>,
}

struct ChildSetElementColumn {
    name: String,
    sql_type: &'static str,
    rust_type: Type,
    /// `Some` for multi-field struct elements (column name == field
    /// name); `None` for single-column leaves.
    inner_field: Option<Ident>,
}

/// The value column of a `HashMap<K, unit-enum V>` child table. The enum
/// is persisted via `walk_type`'s unit-enum TEXT mapping (same as a leaf
/// `local_state` column) with a table-level `CHECK (… IN (variants))`.
struct ChildMapValueColumn {
    /// Column name — snake-case of the value enum ident.
    name: String,
    /// `V` — the unit-only enum type. Drives save/load through `walk_type`.
    rust_type: Type,
    /// Variant names (declaration order) for the `CHECK` constraint.
    check_variants: Vec<String>,
}

/// Recipe for one top-level payload struct field. Carries enough info for
/// both save (accessor + write semantics) and load (column indices +
/// reconstruction) emitters.
enum FieldPlan {
    /// Field type == K — reconstructed from the row's PK on load.
    PkWhole { field: Ident },
    /// Single-column leaf (primitive, newtype, unit-only enum, fixed
    /// array, Option<leaf>, Vec<u8>). Save/load go through `walk_type`.
    Leaf {
        field: Ident,
        column: usize,
        rust_type: Box<Type>,
        /// Path from `payload` binding root to the field.
        accessor: TokenStream,
    },
    /// Nested struct — recurses via `inner` plans. No columns at this level.
    NestedStruct {
        field: Ident,
        struct_ident: Ident,
        inner: Vec<FieldPlan>,
    },
    /// A discriminator enum: one `_kind` column + one `_<variant>`
    /// column per payload-carrying variant.
    Discriminator {
        field: Ident,
        enum_ident: Ident,
        accessor: TokenStream,
        kind_col: usize,
        variants: Vec<DiscriminatorVariant>,
    },
    /// `HashSet<T>` field on the variant payload — persisted as a side
    /// table keyed by composite PK with cascade-delete. `child_idx`
    /// references `VariantPayload::child_tables`.
    ChildSet { field: Ident, child_idx: usize },
}

struct DiscriminatorVariant {
    ident: Ident,
    kind_str: String,
    /// `Some((column_index, payload_enum_ident, payload_variants))` when
    /// the variant carries a unit-only-enum payload; None for plain unit.
    payload: Option<(usize, Ident, Vec<String>)>,
}

// ============================================================================
// Classifier
// ============================================================================

impl MainTable {
    pub(super) fn classify(f: &syn::Field, reg: &TypeRegistry) -> Option<Self> {
        let model_field = f.ident.clone()?;
        let newtype_ident_str = type_path_last_ident(&f.ty)?;
        let newtype_struct = reg.get_struct(&newtype_ident_str)?;
        let newtype_named = named_fields(newtype_struct)?;

        // First HashMap field is authoritative; other fields are derived
        // indices (rebuilt on load via the newtype's insert_<v> method).
        let mut store_field: Option<(Ident, &syn::Field)> = None;
        for inner in &newtype_named.named {
            if hashmap_kv(&inner.ty).is_some() && store_field.is_none() {
                store_field = Some((inner.ident.clone()?, inner));
            }
        }
        let (store_field_ident, store_syn) = store_field?;
        let (k_ty, v_ty) = hashmap_kv(&store_syn.ty)?;

        // K is a struct; each of its fields becomes a PK column.
        let k_ident_str = type_path_last_ident(k_ty)?;
        let k_struct = reg.get_struct(&k_ident_str)?;
        let k_named = named_fields(k_struct)?;
        let mut pk = Vec::new();
        for f_k in &k_named.named {
            let fname = f_k.ident.clone()?;
            // The PK component must classify (the walker handles it again
            // later); its SQL type is kept for the DDL.
            let sql_type = classify_type(&f_k.ty, reg)?.sql_type;
            pk.push(PkComponent {
                col: fname.to_string(),
                sql_type,
                rust_type: f_k.ty.clone(),
                field_ident: fname,
            });
        }
        if pk.is_empty() {
            return None;
        }
        // V must be an enum.
        let v_ident_str = type_path_last_ident(v_ty)?;
        let v_enum = reg.get_enum(&v_ident_str)?;
        if v_enum.variants.is_empty() {
            return None;
        }

        let v_enum_ident = Ident::new(&v_ident_str, Span::call_site());
        let mut variants = Vec::new();
        for variant in &v_enum.variants {
            variants.extend(classify_variant(
                variant,
                &v_enum_ident,
                "",
                &k_ident_str,
                reg,
            )?);
        }

        // Derive the insert-method name from V: `insert_<snake(V)>`. For
        // V = Item → `insert_item`, the newtype's method.
        let insert_method = format_ident!("insert_{}", pascal_to_snake(&v_ident_str));

        Some(MainTable {
            table_name: model_field.to_string(),
            model_field,
            newtype_ident: Ident::new(&newtype_ident_str, Span::call_site()),
            store_field: store_field_ident,
            pk,
            k_ident: Ident::new(&k_ident_str, Span::call_site()),
            kind_col: "variant_kind".to_string(),
            enum_ident: Ident::new(&v_ident_str, Span::call_site()),
            variants,
            insert_method,
        })
    }

    pub(super) fn ddl(&self) -> String {
        let mut all_names: Vec<String> = Vec::new();
        for pk in &self.pk {
            all_names.push(pk.col.clone());
        }
        all_names.push(self.kind_col.clone());
        for v in &self.variants {
            if let Some(p) = &v.payload {
                for c in &p.columns {
                    all_names.push(c.name.clone());
                }
            }
        }
        let name_w = all_names.iter().map(|n| n.len()).max().unwrap_or(0);
        let type_w = 7; // "INTEGER" is the widest type string we emit.

        let mut lines: Vec<String> = Vec::new();
        for pk in &self.pk {
            let sql_type = pk.sql_type;
            lines.push(format!(
                "    {} {} NOT NULL",
                pad_right(&pk.col, name_w),
                pad_right(sql_type, type_w),
            ));
        }
        lines.push(format!(
            "    {} {} NOT NULL",
            pad_right(&self.kind_col, name_w),
            pad_right("TEXT", type_w),
        ));
        for v in &self.variants {
            if let Some(p) = &v.payload {
                for c in &p.columns {
                    lines.push(format!(
                        "    {} {} NULL",
                        pad_right(&c.name, name_w),
                        pad_right(c.sql_type, type_w),
                    ));
                }
            }
        }

        let pk_cols: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
        lines.push(format!("    PRIMARY KEY ({})", pk_cols.join(", ")));

        let variant_kinds = self
            .variants
            .iter()
            .map(|v| format!("'{}'", v.kind_str))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "    CHECK ({} IN ({}))",
            self.kind_col, variant_kinds
        ));

        for v in &self.variants {
            if let Some(p) = &v.payload {
                for c in &p.columns {
                    if let Some(variants) = &c.check_variants {
                        let vals = variants
                            .iter()
                            .map(|s| format!("'{s}'"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        lines.push(format!(
                            "    CHECK ({name} IS NULL OR {name} IN ({vals}))",
                            name = c.name,
                        ));
                    }
                }
            }
        }

        let main_ddl = format!(
            "CREATE TABLE {} (\n{}\n);",
            self.table_name,
            lines.join(",\n")
        );
        // Emit one child table per variant per `HashSet<_>` field on its
        // payload. The child's PK is the composite (parent PK + element
        // columns) and we cascade on parent delete so the save path can
        // do a simple DELETE FROM <parent>; DELETE FROM <child>;
        // INSERT INTO ... cycle.
        let mut child_ddls: Vec<String> = Vec::new();
        for v in &self.variants {
            let Some(p) = &v.payload else { continue };
            for child in &p.child_tables {
                child_ddls.push(self.format_child_set_ddl(child));
            }
        }
        if child_ddls.is_empty() {
            main_ddl
        } else {
            let mut all = String::with_capacity(
                main_ddl.len() + child_ddls.iter().map(|s| s.len() + 2).sum::<usize>(),
            );
            all.push_str(&main_ddl);
            for child in &child_ddls {
                all.push_str("\n\n");
                all.push_str(child);
            }
            all
        }
    }

    fn format_child_set_ddl(&self, child: &ChildSetTable) -> String {
        let mut all_names: Vec<&str> = Vec::new();
        for pk in &self.pk {
            all_names.push(&pk.col);
        }
        for ec in &child.element_columns {
            all_names.push(&ec.name);
        }
        if let Some(v) = &child.value_column {
            all_names.push(&v.name);
        }
        let name_w = all_names.iter().map(|n| n.len()).max().unwrap_or(0);
        let type_w = 7;

        let mut lines: Vec<String> = Vec::new();
        for pk in &self.pk {
            let sql_type = pk.sql_type;
            lines.push(format!(
                "    {} {} NOT NULL",
                pad_right(&pk.col, name_w),
                pad_right(sql_type, type_w),
            ));
        }
        for ec in &child.element_columns {
            lines.push(format!(
                "    {} {} NOT NULL",
                pad_right(&ec.name, name_w),
                pad_right(ec.sql_type, type_w),
            ));
        }
        // Map value column (`HashMap<K, V>` only): non-PK, NOT NULL TEXT.
        if let Some(v) = &child.value_column {
            lines.push(format!(
                "    {} {} NOT NULL",
                pad_right(&v.name, name_w),
                pad_right("TEXT", type_w),
            ));
        }

        // PK is `(parent PK …, K columns)` — the value column is excluded,
        // so each `K` maps to exactly one `V`.
        let pk_cols: Vec<String> = self
            .pk
            .iter()
            .map(|c| c.col.clone())
            .chain(child.element_columns.iter().map(|c| c.name.clone()))
            .collect();
        lines.push(format!("    PRIMARY KEY ({})", pk_cols.join(", ")));

        let parent_pk_cols: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
        lines.push(format!(
            "    FOREIGN KEY ({}) REFERENCES {}({}) ON DELETE CASCADE",
            parent_pk_cols.join(", "),
            self.table_name,
            parent_pk_cols.join(", "),
        ));

        // CHECK constraining the value enum to its declared variants.
        if let Some(v) = &child.value_column {
            let vals = v
                .check_variants
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("    CHECK ({} IN ({}))", v.name, vals));
        }

        format!(
            "CREATE TABLE {} (\n{}\n);",
            child.table_name,
            lines.join(",\n")
        )
    }
}

fn classify_variant(
    v: &Variant,
    enum_ident: &Ident,
    kind_prefix: &str,
    k_ident: &str,
    reg: &TypeRegistry,
) -> Option<Vec<VariantShape>> {
    let ident = v.ident.clone();
    let kind_str = format!("{kind_prefix}{}", ident);

    match &v.fields {
        Fields::Unit => Some(vec![VariantShape {
            chain: vec![(enum_ident.clone(), ident)],
            kind_str,
            payload: None,
        }]),
        Fields::Unnamed(u) if u.unnamed.len() == 1 => {
            let payload_ty = &u.unnamed.first().unwrap().ty;
            let payload_ident_str = type_path_last_ident(payload_ty)?;

            // Struct payload: existing path. Column-name prefix uses the
            // full (possibly composed) kind_str so nested cases land on
            // distinct names like `tombstone_recoverable_locally_*`.
            if let Some(payload_struct) = reg.get_struct(&payload_ident_str) {
                let snake = pascal_to_snake(&kind_str);
                let mut columns = Vec::new();
                let mut child_tables = Vec::new();
                let field_plans = flatten_struct(
                    &snake,
                    &quote!(payload),
                    payload_struct,
                    reg,
                    k_ident,
                    &mut columns,
                    &mut child_tables,
                )?;
                return Some(vec![VariantShape {
                    chain: vec![(enum_ident.clone(), ident)],
                    kind_str,
                    payload: Some(VariantPayload {
                        struct_ident: Ident::new(&payload_ident_str, Span::call_site()),
                        field_plans,
                        columns,
                        child_tables,
                    }),
                }]);
            }

            // Enum payload — recurse and produce one synthetic VariantShape
            // per inner variant. Inner variants become their own row-kinds
            // in the schema; the kind_prefix carries the outer name down
            // so column names stay unique.
            let payload_enum = reg.get_enum(&payload_ident_str)?;
            let payload_enum_ident = Ident::new(&payload_ident_str, Span::call_site());
            let mut out = Vec::new();
            for inner in &payload_enum.variants {
                let inner_shapes =
                    classify_variant(inner, &payload_enum_ident, &kind_str, k_ident, reg)?;
                for inner_shape in inner_shapes {
                    let mut chain = vec![(enum_ident.clone(), ident.clone())];
                    chain.extend(inner_shape.chain);
                    out.push(VariantShape {
                        chain,
                        kind_str: inner_shape.kind_str,
                        payload: inner_shape.payload,
                    });
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// Recursively flatten `s` into columns + field plans. `prefix`
/// accumulates the column-name path; `binding` is the Rust access path
/// from the variant's `payload` binding root.
fn flatten_struct(
    prefix: &str,
    binding: &TokenStream,
    s: &ItemStruct,
    reg: &TypeRegistry,
    k_ident: &str,
    out_cols: &mut Vec<VariantColumn>,
    out_child_tables: &mut Vec<ChildSetTable>,
) -> Option<Vec<FieldPlan>> {
    let named = named_fields(s)?;
    let mut plans = Vec::new();

    for f in &named.named {
        let fname = f.ident.clone()?;
        let fname_str = fname.to_string();
        let fty = &f.ty;
        let subprefix = format!("{prefix}_{fname_str}");
        let subbinding = field_of(binding, &s.ident.to_string(), &fname, reg);

        // PK auto-skip (plain, non-Option): only the whole key. A field
        // that shares a component's type is a value of its own.
        if option_inner(fty).is_none()
            && let Some(tname) = type_path_last_ident(fty)
            && tname == k_ident
        {
            plans.push(FieldPlan::PkWhole { field: fname });
            continue;
        }

        // HashSet<T> → child table scoped by main row's composite PK.
        if let Some(element_ty) = hashset_inner(fty) {
            let element_columns = classify_child_set_columns(element_ty, reg)?;
            let child_idx = out_child_tables.len();
            out_child_tables.push(ChildSetTable {
                table_name: subprefix.clone(),
                accessor: subbinding.clone(),
                element_ty: element_ty.clone(),
                element_columns,
                value_column: None,
            });
            plans.push(FieldPlan::ChildSet {
                field: fname,
                child_idx,
            });
            continue;
        }

        // HashMap<K, unit-only enum V> → child table keyed by composite PK +
        // K, with V as a non-PK TEXT value column. Key columns reuse the
        // HashSet element classification; the value reuses `walk_type`'s
        // unit-enum TEXT mapping. Load reuses the `ChildSet` plan — a
        // `HashMap`, like a `HashSet`, is `Default` and `cloned()` on load.
        // Only matches when V is a unit-only enum; richer map values fall
        // through and the classifier rejects the field.
        if let Some((key_ty, val_ty)) = hashmap_kv(fty)
            && let Some(check_variants) = unit_only_enum_variants(val_ty, reg)
        {
            let element_columns = classify_child_set_columns(key_ty, reg)?;
            let value_col_name = pascal_to_snake(&type_path_last_ident(val_ty)?);
            let child_idx = out_child_tables.len();
            out_child_tables.push(ChildSetTable {
                table_name: subprefix.clone(),
                accessor: subbinding.clone(),
                element_ty: key_ty.clone(),
                element_columns,
                value_column: Some(ChildMapValueColumn {
                    name: value_col_name,
                    rust_type: val_ty.clone(),
                    check_variants,
                }),
            });
            plans.push(FieldPlan::ChildSet {
                field: fname,
                child_idx,
            });
            continue;
        }

        // Discriminator enum: N+1 columns.
        if let Some(plan) =
            try_discriminator(&subprefix, &subbinding, fty, reg, fname.clone(), out_cols)
        {
            plans.push(plan);
            continue;
        }

        // Nested struct (has 2+ named fields in the registry).
        if let Some(nested) = nested_struct_lookup(fty, reg) {
            let struct_ident_str = type_path_last_ident(fty)?;
            let inner = flatten_struct(
                &subprefix,
                &subbinding,
                nested,
                reg,
                k_ident,
                out_cols,
                out_child_tables,
            )?;
            plans.push(FieldPlan::NestedStruct {
                field: fname,
                struct_ident: Ident::new(&struct_ident_str, Span::call_site()),
                inner,
            });
            continue;
        }

        // Leaf: classify produces a ColumnSpec; walker handles save/load.
        let spec = classify_type(fty, reg)?;
        let column = out_cols.len();
        out_cols.push(VariantColumn {
            name: subprefix,
            sql_type: spec.sql_type,
            check_variants: spec.unit_enum_variants.clone(),
        });
        plans.push(FieldPlan::Leaf {
            field: fname,
            column,
            rust_type: Box::new(fty.clone()),
            accessor: subbinding,
        });
    }

    Some(plans)
}

/// Classify the columns needed to persist one element of a
/// `HashSet<T>` payload field. Mirrors the sibling-shape's
/// `hashmap_of_struct::classify_child_element_columns`: multi-field
/// structs flatten into one column per field, and primitive / newtype
/// leaves collapse into a single column whose name is the snake-case of
/// `T`'s ident.
fn classify_child_set_columns(
    element_ty: &Type,
    reg: &TypeRegistry,
) -> Option<Vec<ChildSetElementColumn>> {
    if let Some(ident) = type_path_last_ident(element_ty)
        && let Some(s) = reg.get_struct(&ident)
        && let Fields::Named(n) = &s.fields
        && n.named.len() > 1
    {
        let mut cols = Vec::with_capacity(n.named.len());
        for inner in &n.named {
            let inner_ident = inner.ident.clone()?;
            let spec: ColumnSpec = classify_type(&inner.ty, reg)?;
            cols.push(ChildSetElementColumn {
                name: inner_ident.to_string(),
                sql_type: spec.sql_type,
                rust_type: inner.ty.clone(),
                inner_field: Some(inner_ident),
            });
        }
        return Some(cols);
    }
    let spec: ColumnSpec = classify_type(element_ty, reg)?;
    let col_name = type_path_last_ident(element_ty)
        .map(|s| pascal_to_snake(&s))
        .unwrap_or_else(|| "value".to_string());
    Some(vec![ChildSetElementColumn {
        name: col_name,
        sql_type: spec.sql_type,
        rust_type: element_ty.clone(),
        inner_field: None,
    }])
}

fn try_discriminator(
    prefix: &str,
    binding: &TokenStream,
    ty: &Type,
    reg: &TypeRegistry,
    field_ident: Ident,
    out_cols: &mut Vec<VariantColumn>,
) -> Option<FieldPlan> {
    let enum_ident_str = type_path_last_ident(ty)?;
    let enum_def = reg.get_enum(&enum_ident_str)?;
    if enum_def.variants.is_empty() {
        return None;
    }

    // Every variant is Unit or Unnamed(1). Unnamed(1) must carry a
    // unit-only-enum payload.
    struct Cand {
        ident: Ident,
        kind_str: String,
        payload: Option<(Type, Vec<String>)>,
    }
    let mut cands = Vec::new();
    for v in &enum_def.variants {
        let kind_str = v.ident.to_string();
        match &v.fields {
            Fields::Unit => cands.push(Cand {
                ident: v.ident.clone(),
                kind_str,
                payload: None,
            }),
            Fields::Unnamed(u) if u.unnamed.len() == 1 => {
                let ity = &u.unnamed.first().unwrap().ty;
                let variants = unit_only_enum_variants(ity, reg)?;
                cands.push(Cand {
                    ident: v.ident.clone(),
                    kind_str,
                    payload: Some((ity.clone(), variants)),
                });
            }
            _ => return None,
        }
    }
    if !cands.iter().any(|c| c.payload.is_some()) {
        return None;
    }

    let kind_col = out_cols.len();
    out_cols.push(VariantColumn {
        name: format!("{prefix}_kind"),
        sql_type: "TEXT",
        check_variants: Some(cands.iter().map(|c| c.kind_str.clone()).collect()),
    });

    let mut plan_variants = Vec::new();
    for cand in cands {
        if let Some((payload_ty, payload_variants)) = cand.payload {
            let col_idx = out_cols.len();
            let variant_col = format!("{prefix}_{}", pascal_to_snake(&cand.ident.to_string()));
            out_cols.push(VariantColumn {
                name: variant_col,
                sql_type: "TEXT",
                check_variants: Some(payload_variants.clone()),
            });
            let payload_ident_str = type_path_last_ident(&payload_ty)?;
            plan_variants.push(DiscriminatorVariant {
                ident: cand.ident,
                kind_str: cand.kind_str,
                payload: Some((
                    col_idx,
                    Ident::new(&payload_ident_str, Span::call_site()),
                    payload_variants,
                )),
            });
        } else {
            plan_variants.push(DiscriminatorVariant {
                ident: cand.ident,
                kind_str: cand.kind_str,
                payload: None,
            });
        }
    }

    Some(FieldPlan::Discriminator {
        field: field_ident,
        enum_ident: Ident::new(&enum_ident_str, Span::call_site()),
        accessor: binding.clone(),
        kind_col,
        variants: plan_variants,
    })
}

/// Build a chain of `Outer::Variant(Inner::Variant(leaf))` either as a
/// match pattern (caller passes a binding ident wrapped in `quote!`) or
/// as a value construction (caller passes a struct literal). Used by
/// both `emit_save` and `emit_load`.
fn build_chain_pattern(chain: &[(Ident, Ident)], leaf: Option<TokenStream>) -> TokenStream {
    let mut acc = leaf;
    for (enum_id, var_id) in chain.iter().rev() {
        acc = Some(match acc {
            Some(prev) => quote!(#enum_id::#var_id(#prev)),
            None => quote!(#enum_id::#var_id),
        });
    }
    acc.unwrap_or_else(|| quote!())
}

fn nested_struct_lookup<'a>(ty: &Type, reg: &'a TypeRegistry) -> Option<&'a ItemStruct> {
    let ident = type_path_last_ident(ty)?;
    let s = reg.get_struct(&ident)?;
    if let Fields::Named(n) = &s.fields
        && n.named.len() >= 2
    {
        return Some(s);
    }
    None
}

// ============================================================================
// sql_save
// ============================================================================

impl MainTable {
    pub(super) fn emit_save(&self, reg: &TypeRegistry) -> TokenStream {
        let store = field_of(
            &model_field(&self.model_field),
            &self.newtype_ident.to_string(),
            &self.store_field,
            reg,
        );
        let table = &self.table_name;

        let mut all_col_names: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
        all_col_names.push(self.kind_col.clone());
        for v in &self.variants {
            if let Some(p) = &v.payload {
                for c in &p.columns {
                    all_col_names.push(c.name.clone());
                }
            }
        }
        let placeholders = (1..=all_col_names.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let insert_sql = format!(
            "INSERT INTO {table} ({}) VALUES ({placeholders})",
            all_col_names.join(", ")
        );
        let delete_sql = format!("DELETE FROM {table}");

        let mut col_offsets: Vec<usize> = Vec::with_capacity(self.variants.len());
        let mut total_variant_cols = 0usize;
        for v in &self.variants {
            col_offsets.push(total_variant_cols);
            total_variant_cols += v.payload.as_ref().map(|p| p.columns.len()).unwrap_or(0);
        }

        let pk_saves: Vec<TokenStream> = self
            .pk
            .iter()
            .map(|c| {
                let accessor = field_of(&quote!(k), &self.k_ident.to_string(), &c.field_ident, reg);
                walk_type(&accessor, &c.rust_type, reg)
                    .expect("classifier validated PK component")
                    .save_expr
            })
            .collect();

        // Collect every child-set table across all variants so we can
        // DELETE / prepare INSERT statements before walking rows.
        let mut child_specs: Vec<(usize, usize, &ChildSetTable)> = Vec::new();
        for (vi, v) in self.variants.iter().enumerate() {
            if let Some(p) = &v.payload {
                for (ci, child) in p.child_tables.iter().enumerate() {
                    child_specs.push((vi, ci, child));
                }
            }
        }

        let child_deletes: Vec<TokenStream> = child_specs
            .iter()
            .map(|(_, _, child)| {
                let sql = format!("DELETE FROM {}", child.table_name);
                quote!(tx.execute(#sql, [])?;)
            })
            .collect();

        let child_stmt_idents: Vec<Ident> = child_specs
            .iter()
            .map(|(vi, ci, _)| format_ident!("__child_stmt_{}_{}", vi, ci))
            .collect();
        let child_stmt_prepares: Vec<TokenStream> = child_specs
            .iter()
            .zip(child_stmt_idents.iter())
            .map(|((_, _, child), ident)| {
                let mut cols: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
                for ec in &child.element_columns {
                    cols.push(ec.name.clone());
                }
                if let Some(v) = &child.value_column {
                    cols.push(v.name.clone());
                }
                let placeholders = (1..=cols.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "INSERT INTO {} ({}) VALUES ({placeholders})",
                    child.table_name,
                    cols.join(", ")
                );
                quote!(let mut #ident = tx.prepare(#sql)?;)
            })
            .collect();

        let mut match_arms: Vec<TokenStream> = Vec::new();
        for (idx, v) in self.variants.iter().enumerate() {
            let kind_str = &v.kind_str;
            let offset = col_offsets[idx];

            let (pattern, col_saves) = match &v.payload {
                None => (build_chain_pattern(&v.chain, None), Vec::new()),
                Some(p) => {
                    let pat = build_chain_pattern(&v.chain, Some(quote!(payload)));
                    let saves = emit_variant_col_saves(p, reg);
                    (pat, saves)
                }
            };

            let my_col_count = col_saves.len();
            let before = offset;
            let after = total_variant_cols - offset - my_col_count;
            let nulls_before: Vec<TokenStream> = (0..before)
                .map(|_| quote!(::std::option::Option::<::std::string::String>::None))
                .collect();
            let nulls_after: Vec<TokenStream> = (0..after)
                .map(|_| quote!(::std::option::Option::<::std::string::String>::None))
                .collect();

            // Child-set inserts for this variant's payload (if any).
            let child_inserts: Vec<TokenStream> = match &v.payload {
                None => Vec::new(),
                Some(p) => p
                    .child_tables
                    .iter()
                    .enumerate()
                    .map(|(ci, child)| {
                        let stmt_ident = child_stmt_idents
                            .iter()
                            .zip(child_specs.iter())
                            .find(|(_, (vi, c, _))| *vi == idx && *c == ci)
                            .map(|(id, _)| id.clone())
                            .expect("child stmt registered");
                        let accessor = &child.accessor;
                        let elem_saves = emit_child_element_saves(child, reg);
                        let elem_ident = format_ident!("__elem");
                        // Bind each element-column save expression against
                        // `__elem` rather than the original `payload.<field>.<elem>`
                        // accessor used during classification. For a `HashMap`
                        // `__elem` is the key `&K`; for a `HashSet` it is `&T`
                        // — identical shapes, so the key saves are unchanged.
                        let bound_saves: Vec<TokenStream> = elem_saves
                            .iter()
                            .map(|(rust_ty, accessor_to_elem_field, _name)| {
                                let cg = walk_type(accessor_to_elem_field, rust_ty, reg)
                                    .expect("classifier validated element column");
                                cg.save_expr
                            })
                            .collect();
                        // Map (`HashMap<K, V>`): iterate `(key, value)` and
                        // append the value enum save. Set (`HashSet<T>`):
                        // iterate elements, no value column.
                        match &child.value_column {
                            Some(v) => {
                                let val_save = walk_type(&quote!((*__val)), &v.rust_type, reg)
                                    .expect("classifier validated map value enum")
                                    .save_expr;
                                quote! {
                                    for (#elem_ident, __val) in &#accessor {
                                        #stmt_ident.execute(::rusqlite::params![
                                            #(#pk_saves,)*
                                            #(#bound_saves,)*
                                            #val_save,
                                        ])?;
                                    }
                                }
                            }
                            None => quote! {
                                for #elem_ident in &#accessor {
                                    #stmt_ident.execute(::rusqlite::params![
                                        #(#pk_saves,)*
                                        #(#bound_saves,)*
                                    ])?;
                                }
                            },
                        }
                    })
                    .collect(),
            };

            match_arms.push(quote! {
                #pattern => {
                    stmt.execute(::rusqlite::params![
                        #(#pk_saves,)*
                        #kind_str,
                        #(#nulls_before,)*
                        #(#col_saves,)*
                        #(#nulls_after,)*
                    ])?;
                    #(#child_inserts)*
                }
            });
        }

        quote! {
            #(#child_deletes)*
            tx.execute(#delete_sql, [])?;
            let mut stmt = tx.prepare(#insert_sql)?;
            #(#child_stmt_prepares)*
            for (k, v) in &#store {
                match v {
                    #(#match_arms),*
                }
            }
        }
    }
}

/// Returns `(element_field_rust_type, accessor_expr, column_name)` triples
/// describing how to read each column of a single set element from `__elem`.
/// For multi-field struct elements the accessor descends into the named
/// field; for single-column leaves the accessor is `__elem` itself.
fn emit_child_element_saves(
    child: &ChildSetTable,
    reg: &TypeRegistry,
) -> Vec<(Type, TokenStream, String)> {
    let owner = type_path_last_ident(&child.element_ty).unwrap_or_default();
    child
        .element_columns
        .iter()
        .map(|c| {
            let accessor = match &c.inner_field {
                Some(field) => field_of(&quote!(__elem), &owner, field, reg),
                None => quote!((*__elem)),
            };
            (c.rust_type.clone(), accessor, c.name.clone())
        })
        .collect()
}

fn emit_variant_col_saves(p: &VariantPayload, reg: &TypeRegistry) -> Vec<TokenStream> {
    let mut out: Vec<Option<TokenStream>> = (0..p.columns.len()).map(|_| None).collect();
    for plan in &p.field_plans {
        collect_col_saves(plan, &mut out, reg);
    }
    out.into_iter()
        .enumerate()
        .map(|(idx, opt)| {
            opt.unwrap_or_else(|| {
                let name = &p.columns[idx].name;
                let msg = format!("missing save expression for column '{}'", name);
                quote!(compile_error!(#msg))
            })
        })
        .collect()
}

fn collect_col_saves(plan: &FieldPlan, out: &mut [Option<TokenStream>], reg: &TypeRegistry) {
    match plan {
        FieldPlan::PkWhole { .. } => {
            // Not persisted — reconstructed from PK on load.
        }
        FieldPlan::ChildSet { .. } => {
            // Not in the main row — emitted as a side-table insert by
            // emit_save after the main row is written.
        }
        FieldPlan::Leaf {
            column,
            rust_type,
            accessor,
            ..
        } => {
            let cg = walk_type(accessor, rust_type, reg)
                .expect("classifier validated leaf; walker should too");
            let expr = if is_nullable_leaf(rust_type) {
                cg.save_expr
            } else {
                let inner = cg.save_expr;
                quote!(::std::option::Option::Some(#inner))
            };
            out[*column] = Some(expr);
        }
        FieldPlan::NestedStruct { inner, .. } => {
            for p in inner {
                collect_col_saves(p, out, reg);
            }
        }
        FieldPlan::Discriminator {
            accessor,
            kind_col,
            variants,
            enum_ident,
            ..
        } => {
            let kind_arms: Vec<TokenStream> = variants
                .iter()
                .map(|v| {
                    let vid = &v.ident;
                    let kstr = &v.kind_str;
                    match &v.payload {
                        Some(_) => quote!(#enum_ident::#vid(_) => #kstr),
                        None => quote!(#enum_ident::#vid => #kstr),
                    }
                })
                .collect();
            out[*kind_col] = Some(quote! {
                match &#accessor {
                    #(#kind_arms),*
                }
            });

            for v in variants {
                if let Some((col, payload_ident, payload_variants)) = &v.payload {
                    let vid = &v.ident;
                    let inner_arms: Vec<TokenStream> = payload_variants
                        .iter()
                        .map(|pvn| {
                            let pvid = Ident::new(pvn, Span::call_site());
                            quote!(#payload_ident::#pvid => #pvn)
                        })
                        .collect();
                    out[*col] = Some(quote! {
                        match &#accessor {
                            #enum_ident::#vid(inner) => ::std::option::Option::<&'static str>::Some(
                                match inner {
                                    #(#inner_arms),*
                                }
                            ),
                            _ => ::std::option::Option::<&'static str>::None,
                        }
                    });
                }
            }
        }
    }
}

// ============================================================================
// sql_load
// ============================================================================

impl MainTable {
    /// The key built of its components, bound by their names.
    fn key_built(&self, reg: &TypeRegistry) -> TokenStream {
        build_of(
            &self.k_ident,
            self.pk
                .iter()
                .map(|c| {
                    let field = &c.field_ident;
                    (field.clone(), quote!(#field.clone()))
                })
                .collect(),
            reg,
        )
    }

    pub(super) fn emit_load(&self, reg: &TypeRegistry) -> TokenStream {
        let newtype_ident = &self.newtype_ident;
        let enum_ident = &self.enum_ident;
        let table = &self.table_name;
        let insert_method = &self.insert_method;

        let mut select_cols: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
        select_cols.push(self.kind_col.clone());
        for v in &self.variants {
            if let Some(p) = &v.payload {
                for c in &p.columns {
                    select_cols.push(c.name.clone());
                }
            }
        }
        let select_sql = format!("SELECT {} FROM {table}", select_cols.join(", "));

        let pk_loads: Vec<TokenStream> = self
            .pk
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let field = &c.field_ident;
                let cg = walk_type(&quote!(__unused__), &c.rust_type, reg)
                    .expect("classifier validated PK component");
                let load_ty = cg.load_col_type;
                let tmp = format_ident!("__pk_raw_{}", idx);
                let construct = (cg.construct_template)(&tmp);
                quote! {
                    let #field = {
                        let #tmp: #load_ty = row.get(#idx)?;
                        #construct
                    };
                }
            })
            .collect();
        let k_built = self.key_built(reg);

        let pk_count = self.pk.len();
        let kind_idx = pk_count;

        let mut col_offsets: Vec<usize> = Vec::with_capacity(self.variants.len());
        let mut offset = 0usize;
        for v in &self.variants {
            col_offsets.push(offset);
            offset += v.payload.as_ref().map(|p| p.columns.len()).unwrap_or(0);
        }

        // For each variant payload's HashSet field, pre-fetch all child
        // rows into a HashMap keyed on the parent's composite PK.
        // Variant arms read from these maps via the ChildSet plan.
        let mut child_prefetches: Vec<TokenStream> = Vec::new();
        let mut child_map_idents: Vec<Vec<Ident>> = Vec::with_capacity(self.variants.len());
        for (vi, v) in self.variants.iter().enumerate() {
            let mut per_variant: Vec<Ident> = Vec::new();
            if let Some(p) = &v.payload {
                for (ci, child) in p.child_tables.iter().enumerate() {
                    let map_ident = format_ident!("__child_{}_{}", vi, ci);
                    let prefetch = self.emit_child_prefetch(&map_ident, child, reg);
                    child_prefetches.push(prefetch);
                    per_variant.push(map_ident);
                }
            }
            child_map_idents.push(per_variant);
        }

        let mut variant_arms: Vec<TokenStream> = Vec::new();
        for (idx, v) in self.variants.iter().enumerate() {
            let kind_str = &v.kind_str;
            let var_base = pk_count + 1 + col_offsets[idx];
            let body = match &v.payload {
                None => build_chain_pattern(&v.chain, None),
                Some(p) => {
                    let struct_ident = &p.struct_ident;
                    let fields = emit_field_plans_load(
                        &p.field_plans,
                        var_base,
                        reg,
                        &child_map_idents[idx],
                    );
                    let leaf = build_of(struct_ident, fields, reg);
                    build_chain_pattern(&v.chain, Some(leaf))
                }
            };
            variant_arms.push(quote! { #kind_str => #body, });
        }

        quote! {
            #(#child_prefetches)*
            let mut store: ::std::collections::HashMap<_, #enum_ident> =
                ::std::collections::HashMap::new();
            {
                let mut stmt = tx.prepare(#select_sql)?;
                let mut rows = stmt.query([])?;
                while let ::std::option::Option::Some(row) = rows.next()? {
                    // Keep originals alive so variant payloads can
                    // re-reference the key via PkWhole plans.
                    #(#pk_loads)*
                    let __k = #k_built;
                    let __kind: ::std::string::String = row.get(#kind_idx)?;
                    let __v = match __kind.as_str() {
                        #(#variant_arms)*
                        other => return ::std::result::Result::Err(
                            ::rusqlite::Error::FromSqlConversionFailure(
                                #kind_idx,
                                ::rusqlite::types::Type::Text,
                                ::std::boxed::Box::new(::std::io::Error::other(
                                    ::std::format!("unknown variant_kind '{}'", other)
                                )),
                            )
                        ),
                    };
                    store.insert(__k, __v);
                }
            }
            // Rebuild the derived indices on the newtype by feeding each
            // loaded value through its domain insert method.
            let mut newtype = #newtype_ident::default();
            for (_, v) in store {
                newtype.#insert_method(v);
            }
            newtype
        }
    }

    /// Builds the `let __child_<vi>_<ci>: HashMap<KType, HashSet<T>> = …;`
    /// prelude that loads a child-set table into memory before the main
    /// row scan begins.
    fn emit_child_prefetch(
        &self,
        map_ident: &Ident,
        child: &ChildSetTable,
        reg: &TypeRegistry,
    ) -> TokenStream {
        let k_ident = &self.k_ident;
        let element_ty = &child.element_ty;
        let pk_cols: Vec<String> = self.pk.iter().map(|c| c.col.clone()).collect();
        let mut select_cols: Vec<String> = pk_cols.clone();
        for ec in &child.element_columns {
            select_cols.push(ec.name.clone());
        }
        if let Some(v) = &child.value_column {
            select_cols.push(v.name.clone());
        }
        let sql = format!(
            "SELECT {} FROM {}",
            select_cols.join(", "),
            child.table_name
        );

        // Decode PK columns.
        let k_built = self.key_built(reg);
        let pk_loads: Vec<TokenStream> = self
            .pk
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let field = &c.field_ident;
                let cg = walk_type(&quote!(__unused__), &c.rust_type, reg)
                    .expect("classifier validated PK component");
                let load_ty = cg.load_col_type;
                let tmp = format_ident!("__cpk_raw_{}", idx);
                let construct = (cg.construct_template)(&tmp);
                quote! {
                    let #field = {
                        let #tmp: #load_ty = row.get(#idx)?;
                        #construct
                    };
                }
            })
            .collect();

        // Decode element columns. Multi-field structs construct `T { f: .. }`;
        // single-column leaves go through walk_type.
        let elem_base = self.pk.len();
        let elem_construct = emit_child_element_load(child, elem_base, reg);

        // `HashMap<K, V>`: accumulate into `HashMap<ParentK, HashMap<K, V>>`,
        // decoding the value enum (TEXT, NOT NULL) from the column after the
        // key columns. `HashSet<T>`: accumulate into
        // `HashMap<ParentK, HashSet<T>>`. The `ChildSet` load plan
        // (`.get(&__k).cloned().unwrap_or_default()`) serves both.
        match &child.value_column {
            Some(v) => {
                let value_ty = &v.rust_type;
                let value_idx = self.pk.len() + child.element_columns.len();
                let val_cg = walk_type(&quote!(__unused__), value_ty, reg)
                    .expect("classifier validated map value enum");
                let val_load_ty = val_cg.load_col_type;
                let val_tmp = format_ident!("__cval_raw");
                let val_construct = (val_cg.construct_template)(&val_tmp);
                quote! {
                    let #map_ident: ::std::collections::HashMap<#k_ident, ::std::collections::HashMap<#element_ty, #value_ty>> = {
                        let mut acc: ::std::collections::HashMap<#k_ident, ::std::collections::HashMap<#element_ty, #value_ty>> =
                            ::std::collections::HashMap::new();
                        let mut stmt = tx.prepare(#sql)?;
                        let mut rows = stmt.query([])?;
                        while let ::std::option::Option::Some(row) = rows.next()? {
                            #(#pk_loads)*
                            let __ck = #k_built;
                            let __celem: #element_ty = #elem_construct;
                            let __cval: #value_ty = {
                                let #val_tmp: #val_load_ty = row.get(#value_idx)?;
                                #val_construct
                            };
                            acc.entry(__ck).or_default().insert(__celem, __cval);
                        }
                        acc
                    };
                }
            }
            None => quote! {
                let #map_ident: ::std::collections::HashMap<#k_ident, ::std::collections::HashSet<#element_ty>> = {
                    let mut acc: ::std::collections::HashMap<#k_ident, ::std::collections::HashSet<#element_ty>> =
                        ::std::collections::HashMap::new();
                    let mut stmt = tx.prepare(#sql)?;
                    let mut rows = stmt.query([])?;
                    while let ::std::option::Option::Some(row) = rows.next()? {
                        #(#pk_loads)*
                        let __ck = #k_built;
                        let __celem: #element_ty = #elem_construct;
                        acc.entry(__ck).or_insert_with(::std::collections::HashSet::new).insert(__celem);
                    }
                    acc
                };
            },
        }
    }
}

/// Single expression that decodes one set element from `row`. Multi-field
/// struct elements reconstruct via `T { field1: ..., field2: ... }`;
/// single-column leaves go through `walk_type::construct_template`.
fn emit_child_element_load(child: &ChildSetTable, base: usize, reg: &TypeRegistry) -> TokenStream {
    if child.element_columns.len() == 1 && child.element_columns[0].inner_field.is_none() {
        // Single-column leaf.
        let col = &child.element_columns[0];
        let cg = walk_type(&quote!(__unused__), &col.rust_type, reg)
            .expect("classifier validated child element column");
        let load_ty = cg.load_col_type;
        let tmp = format_ident!("__celem_raw");
        let construct = (cg.construct_template)(&tmp);
        quote! {
            {
                let #tmp: #load_ty = row.get(#base)?;
                #construct
            }
        }
    } else {
        // Multi-field struct element. Reconstruct by field name.
        let element_ident = type_path_last_ident(&child.element_ty)
            .map(|name| Ident::new(&name, Span::call_site()))
            .expect("a multi-field element is a named type");
        let field_inits: Vec<(Ident, TokenStream)> = child
            .element_columns
            .iter()
            .enumerate()
            .map(|(i, col)| {
                let row_idx = base + i;
                let field = col
                    .inner_field
                    .clone()
                    .expect("multi-field child column has inner_field");
                let cg = walk_type(&quote!(__unused__), &col.rust_type, reg)
                    .expect("classifier validated child element column");
                let load_ty = cg.load_col_type;
                let tmp = format_ident!("__celem_raw_{}", i);
                let construct = (cg.construct_template)(&tmp);
                (
                    field,
                    quote! {{
                        let #tmp: #load_ty = row.get(#row_idx)?;
                        #construct
                    }},
                )
            })
            .collect();
        build_of(&element_ident, field_inits, reg)
    }
}

fn emit_field_plans_load(
    plans: &[FieldPlan],
    var_base: usize,
    reg: &TypeRegistry,
    child_maps: &[Ident],
) -> Vec<(Ident, TokenStream)> {
    plans
        .iter()
        .map(|plan| emit_plan_load(plan, var_base, reg, child_maps))
        .collect()
}

fn emit_plan_load(
    plan: &FieldPlan,
    var_base: usize,
    reg: &TypeRegistry,
    child_maps: &[Ident],
) -> (Ident, TokenStream) {
    match plan {
        FieldPlan::PkWhole { field } => (field.clone(), quote!(__k.clone())),
        FieldPlan::Leaf {
            field,
            column,
            rust_type,
            ..
        } => {
            let row_idx = var_base + column;
            (
                field.clone(),
                emit_leaf_load(field, row_idx, rust_type, reg),
            )
        }
        FieldPlan::NestedStruct {
            field,
            struct_ident,
            inner,
        } => {
            let inner_fields = emit_field_plans_load(inner, var_base, reg, child_maps);
            (field.clone(), build_of(struct_ident, inner_fields, reg))
        }
        FieldPlan::Discriminator {
            field,
            enum_ident,
            kind_col,
            variants,
            ..
        } => (
            field.clone(),
            emit_discriminator_load(enum_ident, *kind_col, variants, var_base),
        ),
        FieldPlan::ChildSet { field, child_idx } => {
            let map_ident = &child_maps[*child_idx];
            (
                field.clone(),
                quote!(#map_ident.get(&__k).cloned().unwrap_or_default()),
            )
        }
    }
}

/// Walker-driven leaf load: no hardcoded type list. Walker resolves the
/// whole chain (Option → newtype → unit-enum → primitive) via the
/// registry, so adding a new newtype to the domain "just works".
fn emit_leaf_load(field: &Ident, row_idx: usize, ty: &Type, reg: &TypeRegistry) -> TokenStream {
    let cg = walk_type(&quote!(__unused__), ty, reg)
        .expect("classifier validated leaf; walker should too");
    let load_ty = cg.load_col_type;
    let tmp = format_ident!("__leaf_raw");
    let construct = (cg.construct_template)(&tmp);

    if is_nullable_leaf(ty) {
        quote! {
            {
                let #tmp: #load_ty = row.get(#row_idx)?;
                #construct
            }
        }
    } else {
        let label = field.to_string();
        quote! {
            {
                let opt: ::std::option::Option<#load_ty> = row.get(#row_idx)?;
                let #tmp: #load_ty = match opt {
                    ::std::option::Option::Some(x) => x,
                    ::std::option::Option::None => {
                        return ::std::result::Result::Err(
                            ::rusqlite::Error::FromSqlConversionFailure(
                                #row_idx,
                                ::rusqlite::types::Type::Null,
                                ::std::boxed::Box::new(::std::io::Error::other(
                                    ::std::format!("column for '{}' unexpectedly NULL", #label)
                                )),
                            )
                        );
                    }
                };
                #construct
            }
        }
    }
}

fn emit_discriminator_load(
    enum_ident: &Ident,
    kind_col: usize,
    variants: &[DiscriminatorVariant],
    var_base: usize,
) -> TokenStream {
    let kind_idx = var_base + kind_col;
    let mut arms: Vec<TokenStream> = Vec::new();
    for v in variants {
        let vident = &v.ident;
        let kstr = &v.kind_str;
        match &v.payload {
            None => arms.push(quote!(#kstr => #enum_ident::#vident,)),
            Some((col, payload_ident, payload_variants)) => {
                let payload_idx = var_base + col;
                let inner_arms: Vec<TokenStream> = payload_variants
                    .iter()
                    .map(|pvn| {
                        let pvid = Ident::new(pvn, Span::call_site());
                        quote!(#pvn => #payload_ident::#pvid,)
                    })
                    .collect();
                arms.push(quote! {
                    #kstr => {
                        let raw: ::std::string::String = match row.get::<_, ::std::option::Option<::std::string::String>>(#payload_idx)? {
                            ::std::option::Option::Some(s) => s,
                            ::std::option::Option::None => return ::std::result::Result::Err(
                                ::rusqlite::Error::FromSqlConversionFailure(
                                    #payload_idx,
                                    ::rusqlite::types::Type::Null,
                                    ::std::boxed::Box::new(::std::io::Error::other(
                                        ::std::format!("payload column for {} variant unexpectedly NULL",
                                            stringify!(#vident))
                                    )),
                                )
                            ),
                        };
                        let inner = match raw.as_str() {
                            #(#inner_arms)*
                            other => return ::std::result::Result::Err(
                                ::rusqlite::Error::FromSqlConversionFailure(
                                    #payload_idx,
                                    ::rusqlite::types::Type::Text,
                                    ::std::boxed::Box::new(::std::io::Error::other(
                                        ::std::format!("unknown {} variant '{}'",
                                            stringify!(#payload_ident), other)
                                    )),
                                )
                            ),
                        };
                        #enum_ident::#vident(inner)
                    }
                });
            }
        }
    }
    quote! {
        {
            let kind: ::std::string::String = row.get(#kind_idx)?;
            match kind.as_str() {
                #(#arms)*
                other => return ::std::result::Result::Err(
                    ::rusqlite::Error::FromSqlConversionFailure(
                        #kind_idx,
                        ::rusqlite::types::Type::Text,
                        ::std::boxed::Box::new(::std::io::Error::other(
                            ::std::format!("unknown {} kind '{}'",
                                stringify!(#enum_ident), other)
                        )),
                    )
                ),
            }
        }
    }
}
