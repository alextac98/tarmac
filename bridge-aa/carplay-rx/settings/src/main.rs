//! Tarmac settings service. Only the supervisor exposes it to the owner's phone.
mod obd;
mod web;

fn main() -> std::io::Result<()> {
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => web::serve(),
        [flag] if flag == "--self-test" => web::self_test(),
        _ => Err(std::io::Error::other("Usage: tarmac-settings [--self-test]")),
    }
}
