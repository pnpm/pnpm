use super::{
    image_architecture,
    image_system,
    loader_path,
};
use pretty_assertions::assert_eq;

#[test]
fn an_image_is_for_linux_on_the_processor_of_the_host() {
    assert_eq!(image_system("x86_64-linux"), "x86_64-linux");
    assert_eq!(image_system("aarch64-darwin"), "aarch64-linux");
}

#[test]
fn names_the_processor_as_image_formats_do() {
    assert_eq!(image_architecture("x86_64-linux"), Some("amd64"));
    assert_eq!(image_architecture("aarch64-linux"), Some("arm64"));
    assert_eq!(image_architecture("aarch64-darwin"), None);
}

#[test]
fn names_the_loader_path_of_each_processor() {
    assert_eq!(loader_path("x86_64-linux"), Some("lib64/ld-linux-x86-64.so.2"));
    assert_eq!(loader_path("aarch64-linux"), Some("lib/ld-linux-aarch64.so.1"));
    assert_eq!(loader_path("aarch64-darwin"), None);
}
