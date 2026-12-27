fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    winresource::WindowsResource::new()
        .set_icon("../../assets/icon.ico")
        .set("ProductName", "RustySteel")
        .set("FileDescription", "RustySteel recording")
        .compile()
        .expect("embed icon");
}
