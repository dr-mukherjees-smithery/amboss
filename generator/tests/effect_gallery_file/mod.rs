// A gallery's capability: an inline answer, a photo's bytes read from the
// library (`&mut self`, as a platform handle needs), a delete behind the
// user's dialog. `#[capability]` makes its inline view and its read view.
#[amboss_generator::capability]
pub trait GalleryEffects: Default {
    #[amboss_generator::effect(inline)]
    fn keeps_trash(&mut self) -> bool;
    #[amboss_generator::effect(read)]
    fn photo(&mut self, id: String) -> Result<Vec<u8>, GalleryError>;
    #[amboss_generator::effect(action)]
    fn delete(&mut self, id: String) -> Result<(), GalleryError>;
}

pub enum GalleryError {
    Gone,
}
