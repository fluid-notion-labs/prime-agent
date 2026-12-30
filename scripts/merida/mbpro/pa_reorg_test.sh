cd ~/Projects/buildbot/repos/pa-reorg
export CARGO_TARGET_DIR=$HOME/Projects/buildbot/target-merida-demo-reorg PATH=/usr/bin:$PATH
cargo test --release --locked -j3 -p pa-merida 2>&1 | grep -v '^\s*Compiling' | tail -80; echo "test_exit=${PIPESTATUS[0]}"
