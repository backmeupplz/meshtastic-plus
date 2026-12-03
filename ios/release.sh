#!/bin/bash
# Builds the iPhone app and the Mac app (Mac Catalyst), has App Store Connect sign them for distribution and uploads them
# (they then show up in TestFlight).
#   ios/release.sh <version> <build> [key-id issuer-id key.p8]
#   ios/release.sh 0.4.4 8 "$ASC_KEY_ID" "$ASC_ISSUER_ID" "$RUNNER_TEMP/AuthKey.p8"
# NO_UPLOAD=1 stops after the exports (build/export/MeshPlus.ipa, build/export-mac/MeshPlus.pkg). ONLY=ios or ONLY=mac builds one.
# The key defaults to ~/.appstoreconnect/private_keys/AuthKey_3FT23S9NSM.p8. No signing identity is needed: the archive
# is built unsigned, signed ad hoc with the app's identity (adhoc.entitlements; on the Mac also mac.entitlements), and the export is cloud-signed.
set -eo pipefail
[ $# -eq 2 ] || [ $# -eq 5 ] || { sed -n '2,8p' "$0"; exit 1; }
VERSION=$1
BUILD=$2
KEY=${3:-3FT23S9NSM}
ISSUER=${4:-a18f42ff-6c44-410c-badf-50b11de8dbb8}
P8=$(realpath "${5:-$HOME/.appstoreconnect/private_keys/AuthKey_$KEY.p8}") # absolute: the script changes directory
cd "$(dirname "$0")"
# ship <ios|mac> <destination> <export dir> <altool type> <entitlements>
ship() {
  rm -rf "build/$1.xcarchive" "build/$3"
  xcodebuild -project MeshPlus.xcodeproj -scheme MeshPlus -destination "$2" -archivePath "build/$1.xcarchive" \
    MARKETING_VERSION="$VERSION" CURRENT_PROJECT_VERSION="$BUILD" CODE_SIGNING_ALLOWED=NO archive | grep -E 'error:|ARCHIVE'
  codesign -f -s - --entitlements "$5" "build/$1.xcarchive/Products/Applications/MeshPlus.app"
  xcodebuild -exportArchive -archivePath "build/$1.xcarchive" -exportPath "build/$3" -exportOptionsPlist ExportOptions.plist \
    -allowProvisioningUpdates -authenticationKeyPath "$P8" -authenticationKeyID "$KEY" -authenticationKeyIssuerID "$ISSUER" | grep -E 'error:|EXPORT'
  [ -z "$NO_UPLOAD" ] || return 0
  # --apple-id: altool can't look the app up by bundle id on a platform the App Store app doesn't have yet (the Mac)
  xcrun altool --upload-app -f build/"$3"/MeshPlus.* -t "$4" --apple-id "${APP_STORE_APP_ID:-6823711977}" --apiKey "$KEY" --apiIssuer "$ISSUER" --p8-file-path "$P8"
}
# The Mac app is sandboxed, and its identity keys have other names than on the iPhone
mac_entitlements() {
  cp mac.entitlements build/mac-adhoc.entitlements
  /usr/libexec/PlistBuddy -c 'Add :com.apple.application-identifier string ACWP4F58HZ.com.borodutch.meshplus' \
    -c 'Add :com.apple.developer.team-identifier string ACWP4F58HZ' build/mac-adhoc.entitlements
}
mkdir -p build
[ "$ONLY" = mac ] || ship ios 'generic/platform=iOS' export ios adhoc.entitlements
[ "$ONLY" = ios ] || { mac_entitlements; ship mac 'generic/platform=macOS,variant=Mac Catalyst' export-mac macos build/mac-adhoc.entitlements; }
