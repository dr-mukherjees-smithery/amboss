//! Watching: a function watches the fields it borrows `&`. A view does by
//! nature – a change of them makes it stale. A command marked `#[watch]`
//! is a **watcher**: after a step whose flags cover one of the fields it
//! borrows `&` (a model borrowed whole covers all its fields), the runtime
//! fires it – a firing, coalesced (one waiting at most) and paced as a
//! job's run.

/// A watcher as the runtime fires it: the command's name
/// (`<Model>::<command>`) and its event. A watcher takes no event
/// argument, so the event is the same at every firing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watcher<Event> {
    pub name: &'static str,
    pub event: Event,
}
