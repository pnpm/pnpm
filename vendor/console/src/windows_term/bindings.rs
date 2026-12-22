windows_link::link!("kernel32.dll" "system" fn FillConsoleOutputAttribute(hconsoleoutput : HANDLE, wattribute : WORD, nlength : DWORD, dwwritecoord : COORD, lpnumberofattrswritten : LPDWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn FillConsoleOutputCharacterA(hconsoleoutput : HANDLE, ccharacter : CHAR, nlength : DWORD, dwwritecoord : COORD, lpnumberofcharswritten : LPDWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetConsoleCursorInfo(hconsoleoutput : HANDLE, lpconsolecursorinfo : PCONSOLE_CURSOR_INFO) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetConsoleMode(hconsolehandle : HANDLE, lpmode : LPDWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetConsoleScreenBufferInfo(hconsoleoutput : HANDLE, lpconsolescreenbufferinfo : PCONSOLE_SCREEN_BUFFER_INFO) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetFileInformationByHandleEx(hfile : HANDLE, fileinformationclass : FILE_INFO_BY_HANDLE_CLASS, lpfileinformation : LPVOID, dwbuffersize : DWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetNumberOfConsoleInputEvents(hconsoleinput : HANDLE, lpnumberofevents : LPDWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn GetStdHandle(nstdhandle : DWORD) -> HANDLE);
windows_link::link!("kernel32.dll" "system" fn ReadConsoleInputW(hconsoleinput : HANDLE, lpbuffer : PINPUT_RECORD, nlength : DWORD, lpnumberofeventsread : LPDWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn SetConsoleCursorInfo(hconsoleoutput : HANDLE, lpconsolecursorinfo : *const CONSOLE_CURSOR_INFO) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn SetConsoleCursorPosition(hconsoleoutput : HANDLE, dwcursorposition : COORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn SetConsoleMode(hconsolehandle : HANDLE, dwmode : DWORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn SetConsoleTextAttribute(hconsoleoutput : HANDLE, wattributes : WORD) -> BOOL);
windows_link::link!("kernel32.dll" "system" fn SetConsoleTitleW(lpconsoletitle : PCWSTR) -> BOOL);
pub type BOOL = i32;
pub type CHAR = i8;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CONSOLE_CURSOR_INFO {
    pub dwSize: DWORD,
    pub bVisible: BOOL,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CONSOLE_SCREEN_BUFFER_INFO {
    pub dwSize: COORD,
    pub dwCursorPosition: COORD,
    pub wAttributes: WORD,
    pub srWindow: SMALL_RECT,
    pub dwMaximumWindowSize: COORD,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct COORD {
    pub X: SHORT,
    pub Y: SHORT,
}
pub type DWORD = u32;
pub const ENABLE_PROCESSED_INPUT: i32 = 1;
pub const ENABLE_VIRTUAL_TERMINAL_PROCESSING: i32 = 4;
pub type FILE_INFO_BY_HANDLE_CLASS = i32;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FOCUS_EVENT_RECORD {
    pub bSetFocus: BOOL,
}
pub const FOREGROUND_BLUE: i32 = 1;
pub const FOREGROUND_GREEN: i32 = 2;
pub const FOREGROUND_INTENSITY: i32 = 8;
pub const FOREGROUND_RED: i32 = 4;
pub const FileNameInfo: FILE_INFO_BY_HANDLE_CLASS = 2;
pub type HANDLE = *mut core::ffi::c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct INPUT_RECORD {
    pub EventType: WORD,
    pub Event: INPUT_RECORD_0,
}
impl Default for INPUT_RECORD {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub union INPUT_RECORD_0 {
    pub KeyEvent: KEY_EVENT_RECORD,
    pub MouseEvent: MOUSE_EVENT_RECORD,
    pub WindowBufferSizeEvent: WINDOW_BUFFER_SIZE_RECORD,
    pub MenuEvent: MENU_EVENT_RECORD,
    pub FocusEvent: FOCUS_EVENT_RECORD,
}
impl Default for INPUT_RECORD_0 {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}
pub const INVALID_HANDLE_VALUE: HANDLE = -1 as _;
pub const KEY_EVENT: i32 = 1;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KEY_EVENT_RECORD {
    pub bKeyDown: BOOL,
    pub wRepeatCount: WORD,
    pub wVirtualKeyCode: WORD,
    pub wVirtualScanCode: WORD,
    pub uChar: KEY_EVENT_RECORD_0,
    pub dwControlKeyState: DWORD,
}
impl Default for KEY_EVENT_RECORD {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub union KEY_EVENT_RECORD_0 {
    pub UnicodeChar: WCHAR,
    pub AsciiChar: CHAR,
}
impl Default for KEY_EVENT_RECORD_0 {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}
pub type LPDWORD = *mut u32;
pub type LPVOID = *mut core::ffi::c_void;
pub const MAX_PATH: i32 = 260;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MENU_EVENT_RECORD {
    pub dwCommandId: UINT,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MOUSE_EVENT_RECORD {
    pub dwMousePosition: COORD,
    pub dwButtonState: DWORD,
    pub dwControlKeyState: DWORD,
    pub dwEventFlags: DWORD,
}
pub type PCONSOLE_CURSOR_INFO = *mut CONSOLE_CURSOR_INFO;
pub type PCONSOLE_SCREEN_BUFFER_INFO = *mut CONSOLE_SCREEN_BUFFER_INFO;
pub type PCWSTR = *const u16;
pub type PINPUT_RECORD = *mut INPUT_RECORD;
pub type SHORT = i16;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SMALL_RECT {
    pub Left: SHORT,
    pub Top: SHORT,
    pub Right: SHORT,
    pub Bottom: SHORT,
}
pub const STD_ERROR_HANDLE: DWORD = 4294967284;
pub const STD_INPUT_HANDLE: DWORD = 4294967286;
pub const STD_OUTPUT_HANDLE: DWORD = 4294967285;
pub type UINT = u32;
pub const VK_BACK: i32 = 8;
pub const VK_DELETE: i32 = 46;
pub const VK_DOWN: i32 = 40;
pub const VK_END: i32 = 35;
pub const VK_ESCAPE: i32 = 27;
pub const VK_HOME: i32 = 36;
pub const VK_LEFT: i32 = 37;
pub const VK_MENU: i32 = 18;
pub const VK_RETURN: i32 = 13;
pub const VK_RIGHT: i32 = 39;
pub const VK_SHIFT: i32 = 16;
pub const VK_TAB: i32 = 9;
pub const VK_UP: i32 = 38;
pub type WCHAR = u16;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WINDOW_BUFFER_SIZE_RECORD {
    pub dwSize: COORD,
}
pub type WORD = u16;
