//! Asks GitHub for the latest release as the updates do, and tells what the plugin would make of it. Reads only:
//! nothing is written anywhere.   updatecheck <owner/name> <version that runs> <the plugin's name in the zip>
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [repo, running, name] = &args[..] else {
        eprintln!("usage: updatecheck <owner/name> <version that runs> <plugins/name.asi>");
        std::process::exit(1);
    };
    spotify_radio::update::told(repo, running, name).iter().for_each(|line| println!("{line}"));
}
