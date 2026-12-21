//! Puts the icon and the name Windows shows into the executable. GPUI gives
//! icon number 1 to every window, and `tray.rs` shows it by the clock.

fn main() {
    println!("cargo:rerun-if-changed=assets/notchvox.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("assets/notchvox.ico", "1");
    resource.set("ProductName", "Notchvox").set("FileDescription", "Notchvox");
    resource.compile().expect("the Windows SDK puts the icon into the executable");
}
