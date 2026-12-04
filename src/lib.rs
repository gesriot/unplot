mod baseline;
mod raster;

pub use baseline::trace_baseline;
pub use image::RgbImage;
pub use raster::{Error, decode, encode_png, from_rgba, load};
