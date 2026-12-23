#[path = "../src/locale.rs"]
mod locale;
#[path="../src/markup/parser.rs"]mod parser;
fn main(){
    let text=std::env::args().nth(1).map(|p|std::fs::read_to_string(p).unwrap()).unwrap_or_else(||"Displays a map.\n<p><img src=\"https://chocolateminecraft.com/images/minimap_2020.png\" /></p>\n### Features\n<p>Unlike other mods, <strong>supports terrain</strong> &amp; markers.&nbsp;Works.</p>\n<ul><li>First feature</li><li><em>Second feature</em></li></ul>\n<p><a href=\"https://example.org/docs?a=1&amp;b=2\">Documentation</a></p>".into());
    println!("NORMALIZED\n{}\nBLOCKS\n{:#?}",parser::normalize(&text),parser::parse(&text));
}
