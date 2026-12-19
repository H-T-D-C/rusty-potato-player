fn main() {
    build_palette();
    slint_build::compile("ui/main.slint").expect("compile player UI");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icons/potato.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/potato.ico");
        res.compile().expect("compile Windows application icon");
    }
}

fn build_palette() {
    use std::{env, fs, path::PathBuf};
    const THEME: &str = "ui/theme.slint";
    println!("cargo:rerun-if-changed={THEME}");
    let source = fs::read_to_string(THEME).expect("read theme colors");
    let mut output = String::from("pub const COLORS: &[ColorSpec] = &[\n");
    let mut group = 0;
    let mut index = 0;
    for line in source.lines().map(str::trim) {
        if line.starts_with("// ") {
            group += 1;
        }
        let Some(field) = line.strip_prefix("out property <color> ") else {
            continue;
        };
        let (key, expression) = field.split_once(": ").unwrap();
        let prefix = format!("custom-colors.length > 0 ? custom-colors[{index}] : (");
        let fallback = expression
            .strip_prefix(&prefix)
            .unwrap()
            .strip_suffix(");")
            .unwrap();
        let (light, dark) = fallback
            .strip_prefix("light ? ")
            .and_then(|pair| pair.split_once(" : "))
            .unwrap_or((fallback, fallback));
        let rgba = |hex: &str| {
            let value = u32::from_str_radix(&hex[1..], 16).unwrap();
            if hex.len() == 7 {
                (value << 8) | 255
            } else {
                value
            }
        };
        output.push_str(&format!(
            "ColorSpec {{ key: {:?}, light: {:#010x}, dark: {:#010x}, alpha: {}, group: {group} }},\n",
            key.replace('-', "_"), rgba(light), rgba(dark), light.len() == 9
        ));
        index += 1;
    }
    output.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("palette.rs"),
        output,
    )
    .unwrap();
}
