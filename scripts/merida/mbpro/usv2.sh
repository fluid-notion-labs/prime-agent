set -u
cd ~/Projects/buildbot/repos/prime-agent
wt=~/Projects/buildbot/repos/prime-agent-rel
[ -d $wt ] || git worktree add --detach $wt refs/mb/upstream-sec-v2
git -C $wt checkout -q --detach refs/mb/upstream-sec-v2
export TARGET_SLOT_HOME=$HOME/cargo-target TARGET_SLOT_MAX_BUILDS=1 TARGET_SLOT_COUNT=3
cd $wt
s=$(~/bin/target-slot-script acquire) || exit 98
n=${s##*-}; trap '~/bin/target-slot-script release $n' EXIT
T=~/Projects/buildbot/repos/usv2.log
~/bin/target-slot-script cargo $n -- +1.98.1 check --release --locked -p pa-core -p pa-agent -p pa-cli -p pa-daemon --tests 2>&1 | tail -15 > $T
echo check=${PIPESTATUS[0]} >> $T
~/bin/target-slot-script cargo $n -- +1.98.1 test --release --locked -p pa-daemon --lib auto_compaction rpc::session 2>&1 | tail -15 >> $T
~/bin/target-slot-script cargo $n -- +1.98.1 test --release --locked -p pa-cli --test rpc_mode_e2e auto_compaction 2>&1 | tail -15 >> $T
echo ALLDONE >> $T
