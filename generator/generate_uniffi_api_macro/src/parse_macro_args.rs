use generate_core_api_macro::shell_surface::{ModelFunctions, Supplied};
use proc_macro2::Span;
use syn::{
    Ident, LitStr, Path, Result, Token, bracketed,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

/// The arguments of `#[generate_uniffi_api(...)]`.
pub(crate) struct GenerateUniffiApiArgs {
    /// The UniFFI object the view and query functions are exported on, as
    /// the annotated module names it.
    pub(crate) bridge: Ident,
    /// Where the generated CQRS enums live (`…::shell_api::cqrs`).
    pub(crate) cqrs_module: Path,
    /// Where `Events`, `ProcessingError`, `ViewKind` and `dirty_views` live;
    /// beside `shell_api` unless named.
    pub(crate) runtime_api: Path,
    /// The bridge's error: what a shell value that is no core value, and a
    /// failed query, become.
    pub(crate) error: Path,
    /// The domain model files of `generate_core_api`'s `domain_models: [...]`.
    pub(crate) models: Vec<String>,
    /// Commands and queries a shell does not reach although UniFFI could
    /// carry them (a type that does not cross, a query that must not lock),
    /// per model. Every other command and query is the shell's; a command
    /// with a capability's answer among its arguments (a `Result`) is the
    /// domain's own.
    pub(crate) skip: Vec<ModelFunctions>,
    /// The view files of `generate_core_api`'s `views: [...]`.
    pub(crate) views: Vec<String>,
    /// Arguments the bridge supplies itself (a clock): left out of what the
    /// shell passes, filled with the expression.
    pub(crate) supplied: Supplied,
}

fn parse_files(input: ParseStream) -> Result<Vec<String>> {
    let content;
    bracketed!(content in input);
    let files: Punctuated<LitStr, Token![,]> = Punctuated::parse_terminated(&content)?;
    Ok(files.into_iter().map(|file| file.value()).collect())
}

fn assign_once<T>(slot: &mut Option<T>, value: T, section: &Ident) -> Result<()> {
    if slot.is_some() {
        return Err(syn::Error::new(
            section.span(),
            format!("section '{section}' is given twice"),
        ));
    }
    *slot = Some(value);
    Ok(())
}

fn required<T>(slot: Option<T>, section: &str) -> Result<T> {
    slot.ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            format!("generate_uniffi_api requires `{section}: …`"),
        )
    })
}

impl Parse for GenerateUniffiApiArgs {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut bridge = None;
        let mut cqrs_module = None;
        let mut runtime_api = None;
        let mut error = None;
        let mut models = None;
        let mut skip = None;
        let mut views = None;
        let mut supplied = None;

        while !input.is_empty() {
            let section: Ident = input.parse()?;
            input.parse::<Token![:]>()?;
            match section.to_string().as_str() {
                "bridge" => assign_once(&mut bridge, input.parse()?, &section)?,
                "cqrs_module" => {
                    assign_once(&mut cqrs_module, Path::parse_mod_style(input)?, &section)?
                }
                "runtime_api" => {
                    assign_once(&mut runtime_api, Path::parse_mod_style(input)?, &section)?
                }
                "error" => assign_once(&mut error, Path::parse_mod_style(input)?, &section)?,
                "models" => assign_once(&mut models, parse_files(input)?, &section)?,
                "skip" => assign_once(&mut skip, ModelFunctions::parse_section(input)?, &section)?,
                "views" => assign_once(&mut views, parse_files(input)?, &section)?,
                "supplied" => assign_once(&mut supplied, input.parse()?, &section)?,
                other => {
                    return Err(syn::Error::new(
                        section.span(),
                        format!("unsupported section '{other}' in generate_uniffi_api"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        let cqrs_module: Path = required(cqrs_module, "cqrs_module")?;
        let runtime_api = runtime_api.unwrap_or_else(|| {
            let mut path = cqrs_module.clone();
            path.segments.pop();
            path.segments.pop();
            path.segments.push(syn::parse_quote!(runtime_api));
            path
        });
        Ok(Self {
            bridge: required(bridge, "bridge")?,
            cqrs_module,
            runtime_api,
            error: required(error, "error")?,
            models: models.unwrap_or_default(),
            skip: skip.unwrap_or_default(),
            views: views.unwrap_or_default(),
            supplied: supplied.unwrap_or_default(),
        })
    }
}
