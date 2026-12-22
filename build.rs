fn main() {
    // Embedding needs the Windows SDK, so only do it when building on Windows.
    if cfg!(windows) && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("could not embed the icon");
    }
}
