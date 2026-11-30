//! Embeds the icon in the Windows executable, so Explorer and the taskbar show it.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "deepnest-rust");
        resource.set("FileDescription", "deepnest-rust");
        if let Err(error) = resource.compile() {
            // the app works without it; only the file icon is missing
            println!("cargo:warning=could not embed the icon: {error}");
        }
    }
}
