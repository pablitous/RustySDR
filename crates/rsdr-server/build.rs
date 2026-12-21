// Recompilar cuando cambia la SPA compilada, para que el binario embeba la versión nueva.
fn main() {
    println!("cargo:rerun-if-changed=../../web/dist");
}
