#!/usr/bin/env bash
# Existing public standard test jobs need real reflink storage for positive
# migration fixtures. This bounded disposable XFS image is never a production
# path; no test is skipped and no paid runner/job is added.
set -euo pipefail
[[ $(uname -s) == Linux ]] || { echo 'native COW CI fixture requires Linux' >&2; exit 1; }
: "${RUNNER_TEMP:?}" "${GITHUB_ENV:?}"
[[ $RUNNER_TEMP == /* && -d $RUNNER_TEMP && ! -L $RUNNER_TEMP && -f $GITHUB_ENV && ! -L $GITHUB_ENV ]]
case "${1-}" in
  setup)
    if ! command -v mkfs.xfs >/dev/null; then
      sudo apt-get update -qq
      sudo apt-get install -y -qq xfsprogs
    fi
    root=$(mktemp -d "$RUNNER_TEMP/native-cow.XXXXXXXX")
    chmod 700 "$root"
    mkdir "$root/mnt"
    mounted=0
    finish_failed() {
      if [[ $mounted == 1 ]]; then sudo umount -- "$root/mnt"; fi
      rm -f -- "$root/fs.img"
      rmdir "$root/mnt" "$root"
    }
    trap finish_failed ERR
    truncate -s 8G "$root/fs.img"
    mkfs.xfs -q -f -m reflink=1 "$root/fs.img"
    sudo mount -t xfs -o loop,nodev,nosuid "$root/fs.img" "$root/mnt"
    mounted=1
    sudo chown "$(id -u):$(id -g)" "$root/mnt"
    mkdir -m 700 "$root/mnt/tmp"
    read -r kind uuid extra < <(findmnt -n --mountpoint "$root/mnt" -o FSTYPE,UUID)
    [[ $kind == xfs && $uuid =~ ^[0-9a-f-]{36}$ && -z ${extra-} ]]
    printf 'NATIVE_TEST_ROOT=%s\nNATIVE_TEST_UUID=%s\nTMPDIR=%s\n' "$root" "$uuid" "$root/mnt/tmp" >> "$GITHUB_ENV"
    trap - ERR
    ;;
  cleanup)
    : "${NATIVE_TEST_ROOT:?}" "${NATIVE_TEST_UUID:?}"
    root=$NATIVE_TEST_ROOT
    [[ $root == "$RUNNER_TEMP"/native-cow.* && ${root#"$RUNNER_TEMP"/native-cow.} =~ ^[A-Za-z0-9]{8}$ && -d $root && ! -L $root ]]
    read -r kind uuid source extra < <(findmnt -n --mountpoint "$root/mnt" -o FSTYPE,UUID,SOURCE)
    [[ $kind == xfs && $uuid == "$NATIVE_TEST_UUID" && $source =~ ^/dev/loop[0-9]+$ && -z ${extra-} ]]
    loop=$(sudo losetup --noheadings --output NAME --associated "$root/fs.img")
    [[ $loop == "$source" ]]
    sudo umount -- "$root/mnt"
    rm -- "$root/fs.img"
    rmdir "$root/mnt" "$root"
    printf 'NATIVE_TEST_ROOT=\nNATIVE_TEST_UUID=\nTMPDIR=%s\n' "$RUNNER_TEMP" >> "$GITHUB_ENV"
    ;;
  *) echo 'expected setup or cleanup' >&2; exit 2 ;;
esac
