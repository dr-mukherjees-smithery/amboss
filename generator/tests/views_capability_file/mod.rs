use crate::good_source_file::MyGoodDomainModel;

/// A view over one model, with the clock capability and a value only the
/// shell knows.
#[amboss_generator::view]
pub fn day_label(good: &MyGoodDomainModel, clock: &impl ClockEffects, scope: u8) -> String {
    format!("{}:{}:{scope}", good.items.len(), clock.now_ms())
}
