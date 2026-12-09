use std::time::Instant;

fn main() {
    let path = "/tmp/gitbench".to_string();
    let status = version_control::git_status(path.clone()).unwrap();
    let paths: Vec<String> = status.files.iter().map(|f| f.path.clone()).collect();
    println!("{} paths", paths.len());

    let t = Instant::now();
    for p in paths.iter().take(200) { version_control::git_add(path.clone(), p.clone()).unwrap(); }
    let one_by_one = t.elapsed().as_millis();
    version_control::git_reset_all(path.clone()).unwrap();
    println!("one at a time x200: {one_by_one} ms  (~{} ms for 3000)", one_by_one * 15);

    let t = Instant::now();
    version_control::git_add_paths(path.clone(), paths.clone()).unwrap();
    println!("git_add_paths x3000: {} ms", t.elapsed().as_millis());

    let t = Instant::now();
    version_control::git_reset_paths(path.clone(), paths.clone()).unwrap();
    println!("git_reset_paths x3000: {} ms", t.elapsed().as_millis());

    let t = Instant::now();
    let status = version_control::git_status(path.clone()).unwrap();
    println!("git_status: {} ms ({} entries)", t.elapsed().as_millis(), status.files.len());
    let t = Instant::now();
    let stats = version_control::git_status_diff_stats(path.clone()).unwrap();
    println!("git_status_diff_stats: {} ms ({} stats)", t.elapsed().as_millis(), stats.len());
}
