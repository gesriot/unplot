mod raster;

pub use image::RgbImage;
pub use raster::{Error, decode, encode_png, from_rgba, load};
