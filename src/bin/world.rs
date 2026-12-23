use async_std::task;
use perfectengine::world::app::{run, Options, USAGE};
use perfectengine::world::settings;

fn main() {
    let kept = settings::load();
    if !kept.is_empty() {
        println!("SETTINGS: {}", kept.join(" "));
    }
    let outcome = match Options::parse(kept.into_iter().chain(std::env::args().skip(1))) {
        Ok(Some(options)) => task::block_on(run(options)),
        Ok(None) => {
            println!("{USAGE}");
            Ok(())
        }
        Err(error) => Err(format!("{error}\n\n{USAGE}")),
    };
    if let Err(error) = outcome {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
