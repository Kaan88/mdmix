Changes since mdmix 0.7.0, not released yet.

## What's new since 0.7.0

- **The window:**
  - The whole window can be used from the keyboard. Tab and Shift+Tab go through every control: the sidebar (output, mute, volume, pages), the page, and the Settings button. Before, only sliders, switches and some buttons were reached.
    - Enter or Space presses a button, opens a page, a gear, a dropdown or the colour picker, and picks a colour swatch.
    - In a dropdown the arrows, Home and End move, Enter picks and Escape closes.
    - Left and Right change a choice such as the output or the mic boost, one step for each press. A held key changes it once, so the output doesn't flip back and forth. Where nothing is chosen yet, Enter picks the first.
    - The arrows also move along the sidebar's pages and a row of colour swatches.
    - A control stays focused through a status read or a reconnect of the G6, and when you switch to another window and back.
    - A key you hold to scroll the page never moves a slider.
    - A button you clicked has no focus ring. A slider you clicked has one, as the arrow keys move it, until you click elsewhere or leave the window.
  - A lighting effect or a saved lighting profile chosen while the G6 is away is refused with a message, not sent later.
  - Tab starts at the control you clicked last, and the page scrolls to the control in focus.

- **Windows accessibility:** UI Automation exposes the pages, control names, values and disabled reasons,
  dropdowns, colour picker and Settings. Status toasts are announced politely.
