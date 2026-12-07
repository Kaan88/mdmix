# Linux setup

Written back from the removed Python guide (git history, `doc/python.md`) for step G10. The Rust `g6` reads and writes
the HID settings on Linux; **the volume, mute and speaker-layout commands go through Windows in the Rust CLI and are refused on Linux**
(USB Audio Control is not ported). `--claim-and-release` and `--reload-audio-services[-no-sudo]` were removed from the Rust CLI. Treat the second half as the plan for G10, not as working.

## USB access for your user

```shell
echo 'SUBSYSTEM=="usb", ATTRS{idVendor}=="041e", ATTRS{idProduct}=="3256", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/50-soundblaster-x-g6.rules
sudo udevadm trigger
```

This is the rule `g6` prints when it cannot open the device. Then install libusb:

```shell
sudo apt-get install -y libusb-1.0-0
```

Optional, so that reloading the audio services needs no password prompt (for G10; the Rust CLI does not run it yet):

```shell
echo "$USER ALL=(ALL:ALL) NOPASSWD: /usr/sbin/alsa force-reload" | sudo tee /etc/sudoers.d/50-soundblaster-x-g6
```

## Audio commands (G10, not yet in Rust)

Volume, mute, mixer and speaker-layout commands go through the USB Audio Control interface, which the kernel's
`snd_usb_audio` owns. The Python version, for such a command, did: stop PipeWire, `modprobe -r snd_usb_audio`, run the
command, `modprobe snd_usb_audio`, start PipeWire; or `--claim-and-release <command> --reload-audio-services` (Python
only; removed from the Rust CLI), which detached the driver for the command and reloaded ALSA after. Both cut system audio for a moment, so they must always be an
explicit opt-in and never run unattended.
