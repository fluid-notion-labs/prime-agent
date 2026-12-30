cd ~/Projects/buildbot/md-src
export CARGO_TARGET_DIR=~/Projects/buildbot/md-view-target
cargo test -j3 -p pa-md-view --no-default-features 2>&1 | grep 'test result'
cargo test -j3 -p pa-merida --test md_view --test md_screenshot 2>&1 | grep -E '^test |test result|panicked|^error'
cargo clippy -j3 -p pa-md-view -p pa-merida --all-targets -- -D warnings 2>&1 | grep -E -A10 '^(error|warning: unused)' | head -80
cargo build -j3 --release -p pa-merida --bin pa-merida 2>&1 | tail -3
echo exit=$?
