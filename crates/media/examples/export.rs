//! `export < job.json` makes a video like the window does. The input has to stay open until it is done.
fn main() {
    let begun = std::time::Instant::now();
    rustysteel_media::export::serve(std::io::stdin(), std::io::stdout());
    eprintln!("{} ms", begun.elapsed().as_millis());
}
