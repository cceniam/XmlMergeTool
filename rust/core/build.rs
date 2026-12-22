use std::{env, fmt::Write, fs, path::PathBuf};

// Inline the existing, locally patched RF 6.1.1 assets at compile time.
// Neither the CLI nor the app needs a Python package or a resource directory.
fn main() {
    let assets = PathBuf::from("../../resources/robot/htmldata/rebot");
    for page in ["log.html", "report.html"] {
        let load = |name: &str| {
            let path = assets.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        };
        let mut output = String::new();
        for line in load(page).lines().map(str::trim_end) {
            if line.starts_with("<!-- JS MODEL -->") {
                output.push_str("<script type=\"text/javascript\">\n<!-- MODEL -->\n</script>\n");
            } else if line.starts_with("<script type=\"text/javascript\" src=") {
                let js = load(line.split('"').nth(3).unwrap());
                writeln!(output, "<script type=\"text/javascript\">\n{js}\n</script>").unwrap();
            } else if line.starts_with("<link rel=\"stylesheet\"") {
                let mut fields = line.split('"');
                let css = load(fields.nth(5).unwrap());
                let media = fields.nth(1).unwrap();
                writeln!(
                    output,
                    "<style type=\"text/css\" media=\"{media}\">\n{css}\n</style>"
                )
                .unwrap();
            } else if line.starts_with("<meta name=\"Generator\"") {
                output.push_str("<meta name=\"Generator\" content=\"XmlMergeTool Rust (RF 6.1.1 compatible)\">\n");
            } else {
                writeln!(output, "{line}").unwrap();
            }
        }
        assert_eq!(output.matches("<!-- MODEL -->").count(), 1);
        fs::write(
            PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(page),
            output,
        )
        .unwrap();
    }
}
