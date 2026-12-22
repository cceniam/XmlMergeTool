fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../../resources/image/logo.ico");
        println!("cargo:rerun-if-env-changed=RC");
        let mut res = winresource::WindowsResource::new();
        if let Some(path) = std::env::var_os("RC")
            && let Some(dir) = std::path::Path::new(&path).parent()
            && dir.is_dir()
        {
            res.set_toolkit_path(dir.to_str().expect("Windows SDK path"));
        }
        res.set_icon("../../resources/image/logo.ico")
            .set("ProductName", "Robot XML Merge Tool")
            .set("FileDescription", "Robot Framework XML 合并工具")
            .compile()
            .expect("compile Windows application icon");
    }
}
