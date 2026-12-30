cd ~/Projects/buildbot/repos/tree-view2 && git fetch -q /tmp/spring2.bundle HEAD:refs/heads/tmp-sv2 && git checkout -q tmp-sv2
export CARGO_TARGET_DIR=$HOME/Projects/buildbot/sv-target PATH=/usr/bin:$PATH
cargo build --release --locked -j3 -p pa-merida --bin pa-merida 2>&1 | grep -v '^\s*\(Compiling\|Downloaded\)' | tail -5; echo exit=${PIPESTATUS[0]}
cp $CARGO_TARGET_DIR/release/pa-merida ~/Projects/buildbot/sv-pa-merida && strip ~/Projects/buildbot/sv-pa-merida && sha256sum ~/Projects/buildbot/sv-pa-merida
