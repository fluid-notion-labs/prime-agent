cd ~/Projects/buildbot/repos/pa-reorg
export CARGO_TARGET_DIR=$HOME/Projects/buildbot/target-merida-demo-reorg PATH=/usr/bin:$PATH
cargo test --locked -j3 -p pa-merida --lib --test a11y_headless 2>&1 | grep -v Compiling | grep -v '^warning\|^ *|\|^ *-->\|^$' | tail -50; echo "test_exit=${PIPESTATUS[0]}"
