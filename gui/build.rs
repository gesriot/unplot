#[path = "../scripts/app_resources.rs"]
mod app_resources;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    app_resources::build("Unplot", "Unplot", "Unplot – оцифровка графиков")
}
