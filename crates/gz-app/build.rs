//! Windows の exe にアイコンを埋め込む。

fn main() {
    println!("cargo:rerun-if-changed=assets/gzplayer.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/gzplayer.ico");
        if let Err(error) = resource.compile() {
            panic!("アイコンを埋め込めません: {error}");
        }
    }
}
