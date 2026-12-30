cd ~/Projects/buildbot/repos/tree-view2 && date > ../sv.start && rm -f ../sv.end ../sv.log
export CARGO_TARGET_DIR=$HOME/Projects/buildbot/sv-target PATH=/usr/bin:$PATH
[ -d $CARGO_TARGET_DIR ] || cp -a $HOME/Projects/buildbot/tv-target $CARGO_TARGET_DIR
cargo test -p pa-merida -j3 --locked 2>&1 | grep -v '^\s*\(Compiling\|Downloaded\)' ; echo exit=${PIPESTATUS[0]}
