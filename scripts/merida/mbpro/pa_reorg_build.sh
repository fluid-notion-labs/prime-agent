cd ~/Projects/buildbot/repos/pa-reorg
date +%s > ../pa-reorg.start; rm -f ../pa-reorg.end
export CARGO_TARGET_DIR=$HOME/Projects/buildbot/target-merida-demo-reorg PATH=/usr/bin:$PATH
[ -d $CARGO_TARGET_DIR ] || cp -a ../prime-agent/target $CARGO_TARGET_DIR
echo "== build"; cargo build --release --locked -j3 -p pa-merida 2>&1 | tail -40; echo "build_exit=${PIPESTATUS[0]}"
