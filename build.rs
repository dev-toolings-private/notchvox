//! Puts the icon and the name Windows shows into the executable. GPUI gives
//! icon number 1 to every window, and `tray.rs` shows it by the clock.

fn main() {
    println!("cargo:rerun-if-changed=assets/murmure.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("assets/murmure.ico", "1");
    resource.set("ProductName", "Murmure").set("FileDescription", "Murmure");
    resource.compile().expect("the Windows SDK puts the icon into the executable");
}
