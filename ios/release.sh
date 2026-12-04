#!/bin/bash
# Builds the iPhone app and the Mac app (Mac Catalyst), has App Store Connect sign them for distribution and uploads them
# (they then show up in TestFlight).
#   ios/release.sh <version> <build> [key-id issuer-id key.p8]
#   ios/release.sh 0.4.4 8 "$ASC_KEY_ID" "$ASC_ISSUER_ID" "$RUNNER_TEMP/AuthKey.p8"
# NO_UPLOAD=1 stops after the exports (build/export/MeshPlus.ipa, build/export-mac/MeshPlus.pkg, build/meshplus-macos.dmg). ONLY=ios or ONLY=mac builds one.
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
# The Mac download (build/meshplus-macos.dmg, attached to the release): the Mac archive signed with the Developer ID
# certificate (DEVID_P12: base64 .p12 with its chain, DEVID_P12_PASSWORD) in a throwaway keychain, notarized and stapled.
# DMG_ONLY=1 makes just this, from the build/mac.xcarchive of an earlier (ONLY=mac) run.
dmg() {
  local id
  kc=$PWD/build/devid.keychain-db # global: the EXIT trap runs after this returns
  security delete-keychain "$kc" 2> /dev/null || true
  security create-keychain -p "" "$kc" && security set-keychain-settings "$kc" && security unlock-keychain -p "" "$kc"
  trap 'security delete-keychain "$kc" 2> /dev/null || true' EXIT
  printf '%s' "$DEVID_P12" | base64 --decode > build/devid.p12
  security import build/devid.p12 -k "$kc" -P "$DEVID_P12_PASSWORD" -T /usr/bin/codesign > /dev/null
  rm build/devid.p12
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "" "$kc" > /dev/null
  security find-identity -p codesigning "$kc" | grep 'Developer ID Application' > /dev/null ||
    { echo "error: no Developer ID Application identity in DEVID_P12"; return 1; }
  # codesign looks for the certificate's issuer, Apple's Developer ID G2 intermediate, only in the keychain search list,
  # which for the CI runner (a launchd daemon, so the system session) is just System.keychain: the copy in the p12
  # doesn't count. The intermediate has to be installed there once per Mac (a developer's login keychain usually has it).
  id=$(security find-identity -v -p codesigning "$kc" | awk -F'"' '/Developer ID Application/ {print $2; exit}')
  [ -n "$id" ] || {
    security find-identity -p codesigning "$kc" | grep 'Developer ID Application' || true # the reason, e.g. CSSMERR_TP_NOT_TRUSTED
    echo "error: the Developer ID certificate isn't valid here: expired, or Apple's Developer ID G2 intermediate isn't on"
    echo "the keychain search list (on the CI runner, System.keychain). To install the intermediate once (as an admin):"
    echo "  curl -fsSO https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer"
    echo "  sudo security add-certificates -k /Library/Keychains/System.keychain DeveloperIDG2CA.cer"
    return 1
  }
  rm -rf build/dmg build/meshplus-macos.dmg && mkdir build/dmg
  ditto build/mac.xcarchive/Products/Applications/MeshPlus.app "build/dmg/Mesh+.app"
  codesign -f -s "$id" --keychain "$kc" -o runtime --timestamp --entitlements mac.entitlements "build/dmg/Mesh+.app"
  ln -s /Applications build/dmg/Applications
  hdiutil create -quiet -volname "Mesh+" -srcfolder build/dmg -fs HFS+ -format UDZO build/meshplus-macos.dmg
  codesign -s "$id" --keychain "$kc" --timestamp build/meshplus-macos.dmg
  # Apple's notary service sometimes drops the connection while we wait: keep waiting on the same submission
  local sub tries=0
  xcrun notarytool submit build/meshplus-macos.dmg --key "$P8" --key-id "$KEY" --issuer "$ISSUER" --wait --timeout 1h \
    > build/notary.log 2>&1 || true
  sub=$(awk '$1 == "id:" {print $2; exit}' build/notary.log)
  until grep -q 'status: Accepted' build/notary.log || [ -z "$sub" ] || ((++tries > 3)); do
    xcrun notarytool wait "$sub" --key "$P8" --key-id "$KEY" --issuer "$ISSUER" --timeout 1h > build/notary.log 2>&1 || true
  done
  grep -q 'status: Accepted' build/notary.log || { cat build/notary.log; echo "error: notarization of $sub failed"; return 1; }
  echo "Notarized ($sub)"
  xcrun stapler staple -q build/meshplus-macos.dmg
}
mkdir -p build
[ -z "$DMG_ONLY" ] || { dmg; exit; }
[ "$ONLY" = mac ] || ship ios 'generic/platform=iOS' export ios adhoc.entitlements
[ "$ONLY" = ios ] || { mac_entitlements; ship mac 'generic/platform=macOS,variant=Mac Catalyst' export-mac macos build/mac-adhoc.entitlements; }
