// A capability whose methods and parameters are named as Rust's keywords.
pub trait PressEffects: Default {
    #[amboss_generator::effect(action, by_id = r#type)]
    fn r#try(&mut self, r#type: String) -> Result<bool, PressEffectsError>;
    #[amboss_generator::effect(inline)]
    fn r#use(&mut self) -> bool;
}

pub enum PressEffectsError {}
