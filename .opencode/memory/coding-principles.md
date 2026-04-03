---
description: Orange3-Web coding principles and conventions
label: coding-principles
limit: 5000
project: orange3web
read_only: false
scope: project
---

# Orange3-Web Coding Principles (2026-03-20)

## Widget Output Convention
- getOutput(portName) → return { path: string|null, ...data }
- path property is MANDATORY for all output port objects
- Use `|| null` for optional paths (never undefined)

## State Management
- getState().outputData MUST be port map: { 'PortName': data }
- Never return raw object reference (circular reference risk)
- saveCanvasState() has WeakSet safety net but don't rely on it

## API Calls
- Always use: headers: { ...WidgetUtils.getApiHeaders() }
- This includes X-Session-ID and X-Tenant-ID

## Backend Data Storage
- save_data_async("prefix/id", data) → add "prefix/" to session_prefixes in data_utils.py
- catch-all DataSessionManager fallback exists but explicit prefix is preferred

## i18n
- All strings: t('key') || 'English Fallback'
- Both en.js and ko.js must have same keys (currently 1732)
- No hardcoded Korean — use locale files

## Security
- File uploads: Path(filename).name to strip directories
- Error messages: generic text, log details server-side
- User input paths: reject is_absolute()

## Testing
- Verify getOutput() returns object with path for each port
- Test downstream data flow after Edit Links port change
- Backend: check session_prefixes includes new data IDs