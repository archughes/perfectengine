use async_std::task;
use perfectengine::world::app::{run, Options, USAGE};

fn main() {
    let outcome = match Options::parse(std::env::args().skip(1)) {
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
