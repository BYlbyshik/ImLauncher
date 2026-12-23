//! Support helper: update only zapret hostlists using the launcher's implementation.
#[path = "../src/locale.rs"]
mod locale;
#[path = "../src/zapret.rs"] mod zapret;
fn main() -> Result<(), String> {
    let root = std::env::args_os().nth(1).ok_or("Укажи папку zapret")?;
    let report = zapret::configure_zapret(std::path::Path::new(&root))?;
    println!("{}", report.summary());
    Ok(())
}
