Output docs/images/demo.gif

# Terminal appearance
Set Width 1440
Set Height 900
Set FontSize 20
Set TypingSpeed 80ms
Set Theme { "name": "NXA Dark", "background": "#07080a", "foreground": "#e7efe9", "cursor": "#39ff88", "selection": "#17452e", "black": "#0c0f12", "red": "#ff7b7b", "green": "#39ff88", "yellow": "#ffd166", "blue": "#7cc7ff", "magenta": "#c6a4ff", "cyan": "#8dffbe", "white": "#e7efe9", "brightBlack": "#85968c", "brightRed": "#ff9d8a", "brightGreen": "#8dffbe", "brightYellow": "#ffe29a", "brightBlue": "#adddff", "brightMagenta": "#dfcaff", "brightCyan": "#adfff1", "brightWhite": "#ffffff" }

# 1. Launch NXA TUI
Type "nxa tui"
Enter

# Wait for the application to initialize
Sleep 3s

# 2. Press Escape
Escape
Sleep 100ms

# 3. Open the help menu
Type ":help"
Enter

# Keep the help menu visible
Sleep 3s

# 4. Close the help menu
Escape
Sleep 50ms

# 5. Select the hosted demo model
Type ":model set deepseek-flash"
Enter
Sleep 500ms

# 6. Return to the main interface
Type "i"
Sleep 50ms

# 7. Send a message
Type "Please summarize @README.md for me."
Enter

# 8. Wait for the Agent response
Sleep 10s
