fn main() {
    slint_build::compile("ui/main.slint").expect("compile player UI");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icons/potato.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/potato.ico");
        res.compile().expect("compile Windows application icon");
    }
}
