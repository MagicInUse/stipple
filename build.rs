fn main() {
    println!("cargo:rerun-if-changed=assets/stipple.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/stipple.ico")
            .set("ProductName", "Stipple")
            .set("FileDescription", "Stipple music visualizer");
        res.compile().expect("embed the Windows icon and version info");
    }
}
