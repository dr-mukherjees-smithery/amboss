pub trait UiEffects: Default {
    #[amboss_generator::effect(action)]
    fn display_alarm(&mut self, message: String) -> Result<(), UiEffectsError>;
    #[amboss_generator::effect(action, by_id = message)]
    fn display_choice_dialog(
        &mut self,
        message: String,
        deny_button_label: String,
        accept_button_label: String,
    ) -> Result<bool, UiEffectsError>;
    #[amboss_generator::effect(write)]
    fn some_other_arg_types(&mut self, number: u8) -> Result<i32, UiEffectsError>;
    /// Waits briefly for a second caller; whether it came. `&self`: two
    /// calls may run at the same time.
    #[amboss_generator::effect(read)]
    fn rendezvous(&self) -> Result<bool, UiEffectsError>;
}

pub enum UiEffectsError {
    UiUnavailable,
}
