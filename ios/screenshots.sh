#!/bin/sh
# Takes the App Store screenshots (UITests/Screenshots) from a release build in every app language on one simulator,
# into $OUT/<language>/<n>-<name>.png. scripts/shots/compose.py then puts them under each locale's captions.
#   DEVICE  simulator udid (default: the booted iPhone 18 Pro Max, for the 6.9" set); an iPhone Duo gives its cover display,
#           a 13" iPad (portrait) the ipad-13 set; "mac" runs the Mac app (Mac Catalyst) on this Mac for the mac set, taking its
#           window (1280x800 pt) in dark mode. It takes over the screen while it runs, signs the app ad hoc and, like every UI
#           test, starts it from a fresh install, wiping the data of a Mesh+ for Mac installed on this Mac
#   LANGS   languages to take, e.g. "de ar" (default: every language in Localizable.xcstrings)
#   OUT     output folder (default ./store-shots)
set -e
cd "$(dirname "$0")"
DEVICE="${DEVICE:-$(xcrun simctl list devices booted | sed -n 's/.*iPhone 18 Pro Max (\([0-9A-F-]*\)) (Booted).*/\1/p' | head -1)}"
[ -n "$DEVICE" ] || { echo "Boot an iPhone 18 Pro Max simulator or set DEVICE" >&2; exit 1; }
LANGS="${LANGS:-$(python3 -c 'import json; s = json.load(open("MeshPlus/Localizable.xcstrings"))["strings"]; print(" ".join(sorted({l for v in s.values() for l in v.get("localizations", {})} | {"en"})))')}"
OUT="$(mkdir -p "${OUT:-store-shots}" && cd "${OUT:-store-shots}" && pwd)"
DATA="${DERIVED_DATA:-build-shots}"
if [ "$DEVICE" = mac ]; then
  DEST="platform=macOS,variant=Mac Catalyst"
  automationmodetool | grep -q "DOES NOT REQUIRE" ||
    { echo "UI tests on the Mac need Automation Mode: sudo automationmodetool enable-automationmode-without-authentication" >&2; exit 1; }
  set -- CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= PROVISIONING_PROFILE_SPECIFIER= ENABLE_HARDENED_RUNTIME=NO # library validation refuses ad hoc test bundles
  export TEST_RUNNER_SHOTS_ARGS="-theme <integer>2</integer> $TEST_RUNNER_SHOTS_ARGS" # the app's own dark theme, leaving the Mac's alone
  BOX="$HOME/Library/Containers/com.borodutch.meshplus.uitests.xctrunner/Data/shots" # the sandboxed test runner can only write here
else
  DEST="platform=iOS Simulator,id=$DEVICE" BOX=
  set --
  xcrun simctl boot "$DEVICE" 2>/dev/null || true
  xcrun simctl ui "$DEVICE" appearance dark
  xcrun simctl status_bar "$DEVICE" override --time 9:41 --dataNetwork wifi --wifiMode active --wifiBars 3 --cellularMode active \
    --cellularBars 4 --batteryState charged --batteryLevel 100
fi
xcodebuild -project MeshPlus.xcodeproj -scheme MeshPlus -configuration Release -destination "$DEST" -derivedDataPath "$DATA" \
  ENABLE_TESTABILITY=YES "$@" build-for-testing > "$OUT/build.log" 2>&1 || { tail -30 "$OUT/build.log"; exit 1; }
failed=""
for lang in $LANGS; do
  rm -rf "${OUT:?}/$lang"
  dir="${BOX:-$OUT}/$lang"
  rm -rf "$dir"
  if TEST_RUNNER_SHOTS="$dir" TEST_RUNNER_STORE_LANG="$lang" \
    xcodebuild -project MeshPlus.xcodeproj -scheme MeshPlus -configuration Release -destination "$DEST" -derivedDataPath "$DATA" \
    -only-testing:UITests/Screenshots/testScreenshots -collect-test-diagnostics never test-without-building > "$OUT/$lang.log" 2>&1; then
    [ "$dir" = "$OUT/$lang" ] || mv "$dir" "$OUT/$lang"
    echo "$lang: $(ls "$OUT/$lang" | tr '\n' ' ')"
  else
    grep -E 'error|failed|XCTAssert' "$OUT/$lang.log" | head -5
    echo "$lang: failed, see $OUT/$lang.log"
    failed="$failed $lang"
  fi
done
[ -z "$failed" ] || { echo "Failed:$failed" >&2; exit 1; }
