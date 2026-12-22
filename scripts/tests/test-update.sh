#!/bin/sh
# Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
# Runs update.sh against a made-up install folder, with GitHub and the download faked.
#   sh scripts/tests/test-update.sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
work=$(mktemp -d)
server=""
trap '[ -n "$server" ] && kill "$server" 2>/dev/null; rm -rf "$work"' EXIT
failures=0

check() { # what, command...
    what=$1; shift
    if "$@"; then echo "  ok    $what"; else echo "  FAIL  $what"; failures=$((failures + 1)); fi
}
holds() { [ "$(cat "$1" 2>/dev/null)" = "$2" ]; }

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) rid=linux-x64 ;;
    Darwin-arm64) rid=osx-arm64 ;;
    Darwin-x86_64) rid=osx-x64 ;;
    *) echo "No release for this system; nothing to test."; exit 0 ;;
esac

mkdir "$work/pkg" "$work/bin"
printf '#!/bin/sh\necho new app\n' > "$work/pkg/UpscalerManager"
echo "new mcp" > "$work/pkg/upscaler-mcp"
echo "9.9.9" > "$work/pkg/VERSION"
chmod +x "$work/pkg/UpscalerManager" "$work/pkg/upscaler-mcp"
(cd "$work/pkg" && zip -qr "$work/pkg.zip" .)
size=$(wc -c < "$work/pkg.zip" | tr -d ' ')
if command -v sha256sum >/dev/null 2>&1; then
    hash=$(sha256sum "$work/pkg.zip" | awk '{print $1}')
else
    hash=$(shasum -a 256 "$work/pkg.zip" | awk '{print $1}')
fi

# curl: the release listing for api.github.com, the package for anything else.
cat > "$work/bin/curl" <<'FAKE'
#!/bin/sh
out=""; url=""
while [ $# -gt 0 ]; do
    case "$1" in
        -o) shift; out=$1 ;;
        -H) shift ;;
        http*) url=$1 ;;
    esac
    shift
done
case "$url" in
    *api.github.com*) cat "$FAKE_DIR/release.json" ;;
    *) cp "$FAKE_DIR/pkg.zip" "$out" ;;
esac
FAKE
chmod +x "$work/bin/curl"

# The listing as GitHub lays it out: another platform first, then this one.
release() { # size digest
    cat > "$work/release.json" <<JSON
{
  "tag_name": "v9.9.9",
  "name": "v9.9.9",
  "assets": [
    {
      "name": "UpscalerManager-9.9.9-other.zip",
      "uploader": { "login": "bot", "id": 1 },
      "size": 1,
      "digest": "sha256:0",
      "browser_download_url": "https://example.invalid/UpscalerManager-9.9.9-other.zip"
    },
    {
      "name": "UpscalerManager-9.9.9-$rid.zip",
      "label": null,
      "uploader": { "login": "bot", "id": 1 },
      "size": $1,
      "digest": $2,
      "browser_download_url": "https://example.invalid/UpscalerManager-9.9.9-$rid.zip"
    }
  ],
  "body": "a \"name\": quoted, {in the notes}"
}
JSON
}

install_dir() {
    rm -rf "$work/app"; mkdir "$work/app"
    printf '#!/bin/sh\necho old app\n' > "$work/app/UpscalerManager"
    echo "old mcp" > "$work/app/upscaler-mcp"
    echo "0.37.0" > "$work/app/VERSION"
    chmod +x "$work/app/UpscalerManager" "$work/app/upscaler-mcp"
}

update() {
    FAKE_DIR="$work" PATH="$work/bin:$PATH" sh "$repo/scripts/update.sh" --dir "$work/app" >"$work/out" 2>&1
}
refused() { ! update; }
updated() {
    check "the app is replaced" cmp -s "$work/app/UpscalerManager" "$work/pkg/UpscalerManager"
    check "the MCP server is replaced" holds "$work/app/upscaler-mcp" "new mcp"
    check "nothing is left set aside" test "$(find "$work/app" -name '*.old' | wc -l)" -eq 0
}
untouched() {
    check "the app is untouched" holds "$work/app/VERSION" "0.37.0"
    check "the MCP server is untouched" holds "$work/app/upscaler-mcp" "old mcp"
}

echo "A matching download:"
install_dir; release "$size" "\"sha256:$hash\""
check "update.sh succeeds" update; updated

echo "No digest recorded:"
install_dir; release "$size" null
check "update.sh succeeds" update; updated

echo "Wrong size:"
install_dir; release 1 "\"sha256:$hash\""
check "update.sh refuses" refused; untouched

echo "Wrong digest:"
install_dir; release "$size" "\"sha256:0000\""
check "update.sh refuses" refused; untouched

if [ "$rid" = linux-x64 ]; then
    echo "The MCP server running:"
    install_dir; release "$size" "\"sha256:$hash\""
    cp "$(command -v sleep)" "$work/app/upscaler-mcp"
    "$work/app/upscaler-mcp" 30 & server=$!
    check "update.sh succeeds" update; updated
fi

[ "$failures" -eq 0 ] || { cat "$work/out"; echo "$failures failed"; exit 1; }
echo "All passed"
