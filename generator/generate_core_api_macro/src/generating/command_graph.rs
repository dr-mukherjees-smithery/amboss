//! The commands' graph, checked for cycles at compile time. A node is a
//! command; an edge is what makes one command run after another:
//!
//! - a **watch** edge from every command whose `&mut` borrows cover what a
//!   watcher watches, to that watcher (`#[watch]`);
//! - a **follow-up** edge from a command that declares its follow-ups
//!   (`#[follows(…)]`) to each command it names – a **settle** edge where
//!   that command takes a call's end (`Result`, `ReadEnd`, `ActionEnd`).
//!
//! A cycle of watch edges alone is refused always: nothing in it decides
//! to stop. A cycle holding a follow-up or settle edge is refused unless
//! one of its commands carries `#[cycle_ends("why it ends")]`; a mark on a
//! command of no such cycle is refused too. A command that does not
//! declare its follow-ups has no follow-up edges: its follow-ups are
//! unknown to the check, a cycle through them is not seen – the runtime's
//! bound on a watcher's chain (`amboss_runtime::STEPS_A_RUN`) is the only
//! guard there, as for a marked cycle of watchers.

use std::collections::{HashMap, VecDeque};

use crate::generating::cqrs_data::Cqrs;
use crate::generating::generate_follows::Follows;
use crate::generating::generate_watching::{Touch, Watching, attribute, borrows_of, functions};
use crate::parsing::basic_parsing::{ParsedDomain, ParsedModel};

/// The mark of the command where a cycle of declared follow-ups ends.
pub(crate) const CYCLE_ENDS: &str = "cycle_ends";

/// A command of the app, `<Model>::<command>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Node {
    model: String,
    command: String,
}

impl std::fmt::Display for Node {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}::{}", self.model, self.command)
    }
}

/// Why one command runs after another.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    /// The first changes `changed`, which the second watches.
    Watch { changed: Touch },
    /// The first names the second as its follow-up.
    Follows,
    /// The first's call settles in the second.
    Settles,
}

#[derive(Debug, Clone, PartialEq)]
struct Edge {
    from: usize,
    to: usize,
    kind: Kind,
}

impl Edge {
    fn is_watch(&self) -> bool {
        matches!(self.kind, Kind::Watch { .. })
    }
}

/// The commands, the edges between them, each command's outgoing edges.
struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    outgoing: HashMap<usize, Vec<usize>>,
}

/// Whether `tipe` is a call's end: `Result<…>`, `ReadEnd<…>`, `ActionEnd<…>`.
fn is_call_end(tipe: &syn::Type) -> bool {
    matches!(tipe, syn::Type::Path(path)
    if path.path.segments.last().is_some_and(|last| {
        ["Result", "ReadEnd", "ActionEnd"].iter().any(|end| last.ident == end)
    }))
}

impl Graph {
    fn of(parsed_models: &[ParsedModel], watchers: &[Watching], follows: &[Follows]) -> Self {
        let models: Vec<String> = parsed_models
            .iter()
            .map(|model| model.ident.to_string())
            .collect();
        let commands: Vec<(Node, Vec<Touch>)> = parsed_models
            .iter()
            .flat_map(|model| {
                let models = &models;
                model
                    .cqrs_commands
                    .iter()
                    .map(Cqrs::signature)
                    .map(move |signature| {
                        let changes = borrows_of(&model.ident, signature, models)
                            .into_iter()
                            .filter(|(_, mutable)| *mutable)
                            .map(|(touch, _)| touch)
                            .collect();
                        (
                            Node {
                                model: model.ident.to_string(),
                                command: signature.fn_ident.to_string(),
                            },
                            changes,
                        )
                    })
            })
            .collect();
        let at: HashMap<Node, usize> = commands
            .iter()
            .enumerate()
            .map(|(at, (node, _))| (node.clone(), at))
            .collect();
        let node_at = |model: &dyn std::fmt::Display, command: &dyn std::fmt::Display| {
            at.get(&Node {
                model: model.to_string(),
                command: command.to_string(),
            })
            .copied()
        };
        let watch_edges = commands
            .iter()
            .enumerate()
            .flat_map(|(from, (_, changes))| {
                watchers.iter().filter_map(move |watching| {
                    let changed = changes.iter().find(|change| {
                        watching
                            .watches
                            .iter()
                            .any(|watched| change.covers(watched))
                    })?;
                    Some(Edge {
                        from,
                        to: node_at(&watching.model, &watching.command)?,
                        kind: Kind::Watch {
                            changed: changed.clone(),
                        },
                    })
                })
            });
        let follow_edges = follows.iter().flat_map(|follows| {
            let from = node_at(&follows.model, &follows.command);
            follows.targets.iter().filter_map(move |target| {
                Some(Edge {
                    from: from?,
                    to: node_at(&target.model, &target.command)?,
                    kind: if target.arguments.iter().any(is_call_end) {
                        Kind::Settles
                    } else {
                        Kind::Follows
                    },
                })
            })
        });
        let edges: Vec<Edge> = watch_edges.chain(follow_edges).collect();
        let mut outgoing: HashMap<usize, Vec<usize>> = HashMap::new();
        for (at, edge) in edges.iter().enumerate() {
            outgoing.entry(edge.from).or_default().push(at);
        }
        Self {
            nodes: commands.into_iter().map(|(node, _)| node).collect(),
            edges,
            outgoing,
        }
    }

    fn node(&self, at: usize) -> String {
        self.nodes
            .get(at)
            .map_or_else(String::new, ToString::to_string)
    }

    /// The edges of a shortest way from `from` to `to` over the edges
    /// `allowed` takes – none when `from` is `to`; None without a way.
    fn way(&self, from: usize, to: usize, allowed: &dyn Fn(&Edge) -> bool) -> Option<Vec<&Edge>> {
        let mut reached_by: HashMap<usize, Option<usize>> = HashMap::from([(from, None)]);
        let mut queue = VecDeque::from([from]);
        while let Some(node) = queue.pop_front() {
            if node == to {
                return Some(self.walked_back(to, &reached_by));
            }
            for &edge_at in self.outgoing.get(&node).into_iter().flatten() {
                let Some(edge) = self.edges.get(edge_at) else {
                    continue;
                };
                if allowed(edge) && !reached_by.contains_key(&edge.to) {
                    reached_by.insert(edge.to, Some(edge_at));
                    queue.push_back(edge.to);
                }
            }
        }
        None
    }

    fn walked_back(&self, to: usize, reached_by: &HashMap<usize, Option<usize>>) -> Vec<&Edge> {
        let mut way = Vec::new();
        let mut node = to;
        while let Some(edge) = reached_by
            .get(&node)
            .copied()
            .flatten()
            .and_then(|edge_at| self.edges.get(edge_at))
        {
            way.push(edge);
            node = edge.from;
        }
        way.reverse();
        way
    }

    /// The cycle through `edge` over the edges `allowed` takes, from the
    /// edge's command round to it again.
    fn cycle_through<'a>(
        &'a self,
        edge: &'a Edge,
        allowed: &dyn Fn(&Edge) -> bool,
    ) -> Option<Vec<&'a Edge>> {
        let back = self.way(edge.to, edge.from, allowed)?;
        Some(std::iter::once(edge).chain(back).collect())
    }

    /// A cycle, step by step.
    fn told(&self, cycle: &[&Edge]) -> String {
        cycle
            .iter()
            .map(|edge| {
                let (from, to) = (self.node(edge.from), self.node(edge.to));
                match &edge.kind {
                    Kind::Watch { changed } => {
                        format!("`{from}` changes `{changed}`, which `{to}` watches")
                    }
                    Kind::Follows => format!("`{from}` names `{to}` as its follow-up"),
                    Kind::Settles => format!("`{from}`'s call settles in `{to}`"),
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// A command marked `#[cycle_ends("…")]`.
struct CycleEnd {
    node: Node,
    ident: syn::Ident,
}

/// Every `#[cycle_ends("…")]` mark.
///
/// # Errors
/// A mark without its reason, with an empty one, or on no command.
fn cycle_ends(
    parsed_domains: &[ParsedDomain],
    parsed_models: &[ParsedModel],
) -> syn::Result<Vec<CycleEnd>> {
    parsed_domains
        .iter()
        .flat_map(|domain| {
            functions(domain)
                .filter_map(|function| attribute(function, CYCLE_ENDS).map(|mark| (function, mark)))
                .map(move |(function, mark)| (domain, function, mark))
        })
        .map(|(domain, function, mark)| {
            let model = &domain.domain_model_ident;
            let name = &function.sig.ident;
            let refused = |why: &str| syn::Error::new_spanned(name, format!("`{model}::{name}`: {why}"));
            let reason = match &mark.meta {
                syn::Meta::List(list) => list.parse_args::<syn::LitStr>().ok(),
                _ => None,
            };
            let Some(reason) = reason else {
                return Err(refused(
                    "`#[cycle_ends(\"…\")]` says why the cycle ends here: the condition this command reads",
                ));
            };
            if reason.value().trim().is_empty() {
                return Err(refused(
                    "`#[cycle_ends(\"…\")]` with an empty reason: say why the cycle ends here",
                ));
            }
            let is_command = parsed_models
                .iter()
                .filter(|parsed| parsed.ident == *model)
                .flat_map(|parsed| &parsed.cqrs_commands)
                .any(|command| *name == command.signature().fn_ident.to_string());
            if !is_command {
                return Err(refused("only a command ends a cycle – a query runs after nothing"));
            }
            Ok(CycleEnd {
                node: Node {
                    model: model.to_string(),
                    command: name.to_string(),
                },
                ident: name.clone(),
            })
        })
        .collect()
}

/// Checks the commands' graph: no cycle of watch edges alone, none with a
/// follow-up or settle edge unless one of its commands is marked
/// `#[cycle_ends("…")]`, no mark on a command of no such cycle.
///
/// # Errors
/// The first cycle or mark that breaks a rule, the cycle told step by step.
pub(crate) fn check(
    parsed_domains: &[ParsedDomain],
    parsed_models: &[ParsedModel],
    watchers: &[Watching],
    follows: &[Follows],
) -> syn::Result<()> {
    let ends = cycle_ends(parsed_domains, parsed_models)?;
    let graph = Graph::of(parsed_models, watchers, follows);
    let ended: Vec<usize> = ends
        .iter()
        .filter_map(|end| graph.nodes.iter().position(|node| *node == end.node))
        .collect();
    let refused = |message: String| Err(syn::Error::new(proc_macro2::Span::call_site(), message));

    let watch = |edge: &Edge| edge.is_watch();
    if let Some(cycle) = graph
        .edges
        .iter()
        .filter(|edge| edge.is_watch())
        .find_map(|edge| graph.cycle_through(edge, &watch))
    {
        return refused(format!(
            "a cycle of watchers without an end – each change fires the next: {}. Nothing in it decides to stop, and no `#[cycle_ends]` can: break it – a watcher must not change, through other watchers, what it watches",
            graph.told(&cycle)
        ));
    }

    let open = |edge: &Edge| !ended.contains(&edge.from) && !ended.contains(&edge.to);
    if let Some(cycle) = graph
        .edges
        .iter()
        .filter(|edge| !edge.is_watch() && open(edge))
        .find_map(|edge| graph.cycle_through(edge, &open))
    {
        return refused(format!(
            "a cycle of commands without a marked end: {}. Mark the command whose condition ends it `#[amboss_generator::cycle_ends(\"why it ends\")]`, or break the cycle",
            graph.told(&cycle)
        ));
    }

    let any = |_: &Edge| true;
    for (end, at) in ends.iter().zip(&ended) {
        let on_a_cycle = graph
            .edges
            .iter()
            .filter(|edge| !edge.is_watch())
            .any(|edge| {
                graph.way(*at, edge.from, &any).is_some() && graph.way(edge.to, *at, &any).is_some()
            });
        if !on_a_cycle {
            return Err(syn::Error::new_spanned(
                &end.ident,
                format!(
                    "`{}`: `#[cycle_ends]` on a command of no cycle of declared follow-ups – the check sees the follow-ups a command declares (`#[follows(…)]`) and the watchers: declare the cycle's follow-ups, or delete the mark",
                    end.node
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use parse_rust_file_macro::parsing::read_rust_files::{ParsedFile, SourceCodeString};

    use super::*;
    use crate::generating::generate_follows::follows;
    use crate::generating::generate_watching::watchers;
    use crate::parsing::basic_parsing::{parse_domains, parse_models};

    /// A bell model whose `impl` holds `functions`: fields `rings`,
    /// `chimes`, `quiet`.
    fn bell_with(functions: &str) -> String {
        format!(
            r#"
            #[derive(Default, amboss_generator::Model)]
            pub struct BellModel {{
                #[ephemeral]
                pub rings: u32,
                #[ephemeral]
                pub chimes: u32,
                #[ephemeral]
                pub quiet: bool,
            }}
            pub enum BellModelProcessingError {{ Refused }}
            #[amboss_generator::model]
            impl BellModel {{
                pub fn ring(#[field] rings: &mut u32) -> Result<EventOutcome, BellModelProcessingError> {{ todo!() }}
                {functions}
            }}
            "#
        )
    }

    fn checked(functions: &str) -> Result<(), String> {
        let files = [ParsedFile {
            base_path: syn::parse_str("crate::bell_model").expect("a path"),
            source_code: SourceCodeString(bell_with(functions)),
        }];
        let domains = parse_domains(&files);
        let models = parse_models(&domains).map_err(|error| error.to_string())?;
        let watchers = watchers(&domains, &models).map_err(|error| error.to_string())?;
        let follows = follows(&domains, &models).map_err(|error| error.to_string())?;
        check(&domains, &models, &watchers, &follows).map_err(|error| error.to_string())
    }

    fn refusal(functions: &str) -> String {
        checked(functions).err().unwrap_or_default()
    }

    // Scenario: one watcher watches the rings and changes the chimes, the
    // other watches the chimes and changes the rings: each change fires
    // the other – refused, both named, also with a mark on one.
    #[test]
    fn a_cycle_of_watchers_is_refused() {
        let watchers = "
            #[amboss_generator::watch]
            pub fn chime(#[field] rings: &u32, #[field] chimes: &mut u32) -> Result<EventOutcome, BellModelProcessingError> { todo!() }
            #[amboss_generator::watch]
            pub fn echo(#[field] chimes: &u32, #[field] rings: &mut u32) -> Result<EventOutcome, BellModelProcessingError> { todo!() }";
        let refused = refusal(watchers);
        assert!(
            refused.starts_with("a cycle of watchers without an end")
                && refused.contains(
                    "`BellModel::chime` changes `BellModel.chimes`, which `BellModel::echo` watches"
                )
                && refused.contains(
                    "`BellModel::echo` changes `BellModel.rings`, which `BellModel::chime` watches"
                ),
            "{refused}"
        );
        let marked_watchers = watchers.replace(
            "pub fn chime",
            "#[amboss_generator::cycle_ends(\"never\")] pub fn chime",
        );
        assert!(marked_watchers.contains("cycle_ends"));
        let marked = refusal(&marked_watchers);
        assert!(
            marked.starts_with("a cycle of watchers without an end"),
            "{marked}"
        );
    }

    // Scenario: a watcher of the rings declares `ring` as its follow-up,
    // which changes the rings: a cycle through a follow-up edge – refused
    // unmarked, accepted with `#[cycle_ends]` on the watcher.
    #[test]
    fn a_cycle_of_declared_follow_ups_needs_a_marked_end() {
        let watcher = "
            #[amboss_generator::watch]
            #[amboss_generator::follows(ring)]
            pub fn ring_on(#[field] rings: &u32) -> Result<EventOutcome<BellModelRingOnFollowUps>, BellModelProcessingError> { todo!() }";
        let refused = refusal(watcher);
        assert!(
            refused.starts_with("a cycle of commands without a marked end")
                && refused.contains("`BellModel::ring_on` names `BellModel::ring` as its follow-up")
                && refused.contains("`BellModel::ring` changes `BellModel.rings`, which `BellModel::ring_on` watches")
                && refused.contains("cycle_ends"),
            "{refused}"
        );
        let marked = watcher.replace(
            "#[amboss_generator::follows(ring)]",
            "#[amboss_generator::follows(ring)]\n            #[amboss_generator::cycle_ends(\"it rings while the bell is not quiet\")]",
        );
        assert_eq!(checked(&marked), Ok(()));
    }

    // Scenario: two commands name each other as follow-ups, no watcher
    // between them: refused unmarked, accepted with a mark on either.
    #[test]
    fn a_cycle_of_follow_ups_alone_needs_a_marked_end() {
        let commands = "
            #[amboss_generator::follows(tock)]
            pub fn tick() -> Result<EventOutcome<BellModelTickFollowUps>, BellModelProcessingError> { todo!() }
            #[amboss_generator::follows(tick)]
            pub fn tock() -> Result<EventOutcome<BellModelTockFollowUps>, BellModelProcessingError> { todo!() }";
        let refused = refusal(commands);
        assert!(
            refused.contains("`BellModel::tick` names `BellModel::tock` as its follow-up")
                && refused.contains("`BellModel::tock` names `BellModel::tick` as its follow-up"),
            "{refused}"
        );
        let marked = commands.replace(
            "#[amboss_generator::follows(tick)]",
            "#[amboss_generator::follows(tick)]\n            #[amboss_generator::cycle_ends(\"tock stops at the hour\")]",
        );
        assert_eq!(checked(&marked), Ok(()));
    }

    // Scenario: a command that takes a call's end (a `Result`) is reached
    // by a settle edge: the cycle is told as such.
    #[test]
    fn a_settle_is_an_edge_of_the_cycle() {
        let commands = "
            #[amboss_generator::follows(rang)]
            pub fn ask() -> Result<EventOutcome<BellModelAskFollowUps>, BellModelProcessingError> { todo!() }
            #[amboss_generator::internal]
            #[amboss_generator::follows(ask)]
            pub fn rang(answer: Result<u32, String>) -> Result<EventOutcome<BellModelRangFollowUps>, BellModelProcessingError> { todo!() }";
        let refused = refusal(commands);
        assert!(
            refused.contains("`BellModel::ask`'s call settles in `BellModel::rang`"),
            "{refused}"
        );
    }

    // Scenario: the watcher rings again through a follow-up it does not
    // declare: the edge is unknown, the cycle not seen – accepted; the
    // runtime's bound is the guard there.
    #[test]
    fn a_cycle_through_an_undeclared_follow_up_is_not_seen() {
        assert_eq!(
            checked(
                "#[amboss_generator::watch]
                 pub fn ring_on(#[field] rings: &u32) -> Result<EventOutcome, BellModelProcessingError> { todo!() }"
            ),
            Ok(())
        );
    }

    // Scenario: a mark on a command of no declared cycle, a mark without
    // its reason or with an empty one, a mark on a query – each refused.
    #[test]
    fn a_mark_that_ends_no_cycle_is_refused() {
        let cases = [
            (
                "#[amboss_generator::cycle_ends(\"it stops\")]
                 pub fn quieten(#[field] quiet: &mut bool) -> Result<EventOutcome, BellModelProcessingError> { todo!() }",
                "`BellModel::quieten`: `#[cycle_ends]` on a command of no cycle of declared follow-ups",
            ),
            (
                "#[amboss_generator::cycle_ends]
                 pub fn quieten(#[field] quiet: &mut bool) -> Result<EventOutcome, BellModelProcessingError> { todo!() }",
                "says why the cycle ends here",
            ),
            (
                "#[amboss_generator::cycle_ends(\" \")]
                 pub fn quieten(#[field] quiet: &mut bool) -> Result<EventOutcome, BellModelProcessingError> { todo!() }",
                "with an empty reason",
            ),
            (
                "#[amboss_generator::cycle_ends(\"it stops\")]
                 pub fn loud(&self) -> Result<bool, BellModelProcessingError> { todo!() }",
                "only a command ends a cycle",
            ),
        ];
        for (functions, why) in cases {
            let refused = refusal(functions);
            assert!(refused.contains(why), "{functions}: {refused}");
        }
    }
}
