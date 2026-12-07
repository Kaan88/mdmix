#!/usr/bin/env bash
# Applies the gaming SBX settings: surround 25, crystalizer 20, bass 10; smart volume and dialog+ off.
# Usage: shell/gaming-profile.sh
exec "$(dirname "$0")/g6.sh" --sbx-surround Enabled --sbx-surround-value 25 --sbx-crystalizer Enabled --sbx-crystalizer-value 20 --sbx-bass Enabled --sbx-bass-value 10 --sbx-smart-volume Disabled --sbx-dialog-plus Disabled
