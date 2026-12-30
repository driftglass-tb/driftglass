//! Gives the program its icon and name, which Windows shows in Explorer, shortcuts and Task Manager.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set("FileDescription", "Driftglass")
        .set("ProductName", "Driftglass")
        .compile()
        .expect("the icon should compile, which needs the Windows SDK");
}
