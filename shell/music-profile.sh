#!/usr/bin/env bash
# Applies the music SBX settings: surround 50, crystalizer 50, bass 30; smart volume and dialog+ off.
# Usage: shell/music-profile.sh
exec "$(dirname "$0")/g6.sh" --sbx-surround Enabled --sbx-surround-value 50 --sbx-crystalizer Enabled --sbx-crystalizer-value 50 --sbx-bass Enabled --sbx-bass-value 30 --sbx-smart-volume Disabled --sbx-dialog-plus Disabled
