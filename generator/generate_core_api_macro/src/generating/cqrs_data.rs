use parse_rust_file_macro::parsing::extract_type::SnakeCaseIdent;
use quote::ToTokens;
use std::fmt;
use syn::Type;

#[derive(Debug, PartialEq, Clone)]
pub enum Cqrs {
    CqrsCommand(CqrsSig),
    CqrsQuery(CqrsSig),
}

#[derive(Debug, PartialEq, Clone)]
pub struct CqrsSig {
    pub fn_ident: SnakeCaseIdent,
    pub receiver: Receiver,
    pub input: Vec<Arg>,
    pub output: Type,
}

/// How a command or query borrows its own model as a whole: `&mut self`,
/// `&self`, or not at all – then it borrows only what its parameters name
/// (a view has no receiver). A command with no receiver and no `&mut`
/// parameter changes nothing.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Receiver {
    None,
    Ref,
    RefMut,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Arg {
    pub ident: SnakeCaseIdent,
    pub tipe: Type,
    pub source: ArgSource,
}

/// Where an argument of a command, a query or a view comes from.
#[derive(Debug, PartialEq, Clone)]
pub enum ArgSource {
    /// The event or the query carries it: what the shell – or the command
    /// that names it as a follow-up – hands in. Every owned argument.
    Event,
    /// A field of a model, `#[field] name: &T` (the own model's field
    /// `name`) or `#[field(Model.name)] alias: &T`: the dispatch hands it
    /// in out of the model's guard.
    Field(FieldBorrow),
    /// Handed in by the dispatch, told apart by its type: a whole model
    /// (`&Model`, `&mut Model`), a capability (`&impl …`), the run of a
    /// job's step (`&JobRun`). Every other borrowed argument.
    ByType,
}

/// The field a `#[field]` parameter borrows.
#[derive(Debug, PartialEq, Clone)]
pub struct FieldBorrow {
    /// The model's name – the own model's for a bare `#[field]`.
    pub model: syn::Ident,
    /// The field's name – the parameter's for a bare `#[field]`.
    pub field: syn::Ident,
    /// `&mut T`: the field counts as changed once the command returns `Ok`.
    pub mutable: bool,
}

impl Arg {
    /// Whether the event or the query carries this argument – the one test
    /// every generator (the core's, FRB's, UniFFI's) uses for what crosses.
    pub fn is_event_arg(&self) -> bool {
        matches!(self.source, ArgSource::Event)
    }

    /// The field this argument borrows, if it is a `#[field]` parameter.
    pub fn field(&self) -> Option<&FieldBorrow> {
        match &self.source {
            ArgSource::Field(field) => Some(field),
            ArgSource::Event | ArgSource::ByType => None,
        }
    }
}

impl Cqrs {
    pub fn signature(&self) -> &CqrsSig {
        match self {
            Cqrs::CqrsCommand(sig) | Cqrs::CqrsQuery(sig) => sig,
        }
    }
    pub fn kind_to_string(&self) -> &str {
        match self {
            Cqrs::CqrsCommand(_) => "Command",
            Cqrs::CqrsQuery(_) => "Query",
        }
    }
    pub fn vec_to_string(cqrs_vec: &[Cqrs]) -> String {
        cqrs_vec
            .iter()
            .map(ToString::to_string)
            .reduce(|acc, s| format!("{acc}\n\t{s},"))
            .unwrap_or("-empty-".to_string())
    }
}

impl fmt::Display for Arg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.ident, self.tipe.to_token_stream())
    }
}
impl fmt::Display for CqrsSig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inputs = if self.input.is_empty() {
            "()".to_owned()
        } else {
            let args = self
                .input
                .iter()
                .map(|arg| arg.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            format!("({})", args)
        };

        write!(
            f,
            "{}{} -> {}",
            self.fn_ident,
            inputs,
            self.output.to_token_stream()
        )
    }
}

impl fmt::Display for Cqrs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cqrs::CqrsCommand(sig) => write!(f, "CqrsCommand {{ sig: {} }}", sig),
            Cqrs::CqrsQuery(sig) => write!(f, "CqrsQuery {{ sig: {} }}", sig),
        }
    }
}
