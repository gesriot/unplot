#[path = "../../scripts/app_resources.rs"]
mod app_resources;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    app_resources::build("Replot", "replot-gui", "Replot – построение графиков")
}
