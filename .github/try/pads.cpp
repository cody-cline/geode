// Temporary: what a program finds out about controllers, in the sandbox and out of it.
#define NOMINMAX
#include <windows.h>
#include <winrt/base.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Gaming.Input.h>
#include <winrt/Windows.Devices.Enumeration.h>
#include <winrt/Windows.Devices.HumanInterfaceDevice.h>
#include <cfgmgr32.h>
#include <hidsdi.h>
#include <psapi.h>
#define DIRECTINPUT_VERSION 0x0800
#include <dinput.h>
#include <cstdio>
#include <string>
#include <vector>
#include <map>
#include <algorithm>
#include <memory>
using namespace winrt;
using namespace Windows::Gaming::Input;
static std::map<HANDLE, int> heard;
static LRESULT CALLBACK Proc(HWND w, UINT m, WPARAM a, LPARAM b) {
  if (m == WM_INPUT) { RAWINPUTHEADER h{}; UINT n = sizeof h; GetRawInputData((HRAWINPUT)b, RID_HEADER, &h, &n, sizeof h); if (h.dwType == RIM_TYPEHID) heard[h.hDevice]++; }
  return DefWindowProcW(w, m, a, b);
}
static void pump(int ms) { DWORD till = GetTickCount() + ms; MSG m; while (GetTickCount() < till) { while (PeekMessageW(&m, 0, 0, 0, PM_REMOVE)) { TranslateMessage(&m); DispatchMessageW(&m); } Sleep(5); } }
static void modules(const char *when) {
  static std::vector<std::wstring> had; HMODULE all[512]; DWORD n = 0; EnumProcessModules(GetCurrentProcess(), all, sizeof all, &n); std::string out;
  for (DWORD i = 0; i < n / sizeof(HMODULE); i++) { wchar_t name[260]; GetModuleBaseNameW(GetCurrentProcess(), all[i], name, 260); std::wstring s = name; if (std::find(had.begin(), had.end(), s) == had.end()) { had.push_back(s); out += to_string(s) + " "; } }
  printf("  loaded %s: %s\n", when, out.c_str());
}
static BOOL CALLBACK Found(LPCDIDEVICEINSTANCEW d, void *n) { printf("  directinput: %ls\n", d->tszProductName); ++*(int *)n; return DIENUM_CONTINUE; }
// With no window, while another program has the one in front.
static int back() {
  init_apartment(apartment_type::multi_threaded);
  WNDCLASSW c{}; c.lpfnWndProc = Proc; c.lpszClassName = L"back"; c.hInstance = GetModuleHandleW(0); RegisterClassW(&c);
  HWND w = CreateWindowW(L"back", L"", 0, 0, 0, 0, 0, HWND_MESSAGE, 0, c.hInstance, 0);
  RAWINPUTDEVICE want[2] = {{1, 5, RIDEV_INPUTSINK | RIDEV_DEVNOTIFY, w}, {1, 4, RIDEV_INPUTSINK | RIDEV_DEVNOTIFY, w}}; printf("registered %d", RegisterRawInputDevices(want, 2, sizeof(RAWINPUTDEVICE))); pump(3000);
  printf(", heard of %zu devices", heard.size()); for (auto &h : heard) printf(", %d times", h.second); printf("\n");
  wchar_t name[200] = L""; GetWindowTextW(GetForegroundWindow(), name, 200); printf("in front is %ls\n", name);
  Gamepad::GamepadAdded([](auto &&, Gamepad const &) { printf("  a gamepad was added\n"); }); pump(4000);
  printf("gaming input: %u, gamepads %u\n", RawGameController::RawGameControllers().Size(), Gamepad::Gamepads().Size());
  for (auto g : Gamepad::Gamepads()) { double low = 9, high = -9; for (int i = 0; i < 60; i++) { auto r = g.GetCurrentReading(); low = std::min(low, r.LeftThumbstickX); high = std::max(high, r.LeftThumbstickX); pump(50); } printf("  moved %.2f to %.2f\n", low, high); }
  return 0;
}
int main(int argc, char **) {
  setvbuf(stdout, 0, _IONBF, 0);
  if (argc > 1) return back();
  init_apartment(apartment_type::multi_threaded);
  WNDCLASSW c{}; c.lpfnWndProc = Proc; c.lpszClassName = L"pads"; c.hInstance = GetModuleHandleW(0); RegisterClassW(&c);
  HWND w = CreateWindowW(L"pads", L"try", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 50, 50, 600, 400, 0, 0, c.hInstance, 0);
  SetForegroundWindow(w); pump(3000); printf("in front %d\n", GetForegroundWindow() == w); modules("at first");
  // The list of devices.
  GUID hid; HidD_GetHidGuid(&hid); ULONG len = 0; CONFIGRET r = CM_Get_Device_Interface_List_SizeW(&len, &hid, 0, CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
  std::vector<wchar_t> list(len + 1); if (!r) r = CM_Get_Device_Interface_ListW(&hid, 0, list.data(), len, CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
  printf("interfaces: answer %lu\n", r);
  for (wchar_t *p = list.data(); *p; p += wcslen(p) + 1) { printf("  %ls:", p); for (DWORD access : {0ul, GENERIC_READ, GENERIC_READ | GENERIC_WRITE}) { HANDLE h = CreateFileW(p, access, 3, 0, OPEN_EXISTING, 0, 0); printf(" %s", h == INVALID_HANDLE_VALUE ? std::to_string(GetLastError()).c_str() : "opened"); if (h != INVALID_HANDLE_VALUE) CloseHandle(h); } printf("\n"); }
  // Raw input.
  UINT n = 0; UINT a = GetRawInputDeviceList(0, &n, sizeof(RAWINPUTDEVICELIST)); std::vector<RAWINPUTDEVICELIST> raw(n + 1); a = GetRawInputDeviceList(raw.data(), &n, sizeof(RAWINPUTDEVICELIST)); printf("raw input: %d of %u, error %lu\n", (int)a, n, GetLastError());
  for (UINT i = 0; i < n && (int)a >= 0; i++) if (raw[i].dwType == RIM_TYPEHID) { wchar_t name[400] = L""; UINT size = 400; UINT b = GetRawInputDeviceInfoW(raw[i].hDevice, RIDI_DEVICENAME, name, &size); RID_DEVICE_INFO info{}; info.cbSize = size = sizeof info; GetRawInputDeviceInfoW(raw[i].hDevice, RIDI_DEVICEINFO, &info, &size); UINT pre = 0; GetRawInputDeviceInfoW(raw[i].hDevice, RIDI_PREPARSEDDATA, 0, &pre); printf("  %p %04lx:%04lx usage %x/%x preparsed %u name %d %ls\n", raw[i].hDevice, info.hid.dwVendorId, info.hid.dwProductId, info.hid.usUsagePage, info.hid.usUsage, pre, (int)b, name); }
  RAWINPUTDEVICE want[2] = {{1, 5, 0, w}, {1, 4, 0, w}}; printf("  registered %d", RegisterRawInputDevices(want, 2, sizeof(RAWINPUTDEVICE))); pump(3000); printf(", heard of %zu devices", heard.size()); for (auto &h : heard) printf(", %p %d times", h.first, h.second); printf("\n");
  // DirectInput.
  IDirectInput8W *di = 0; HRESULT hr = DirectInput8Create(c.hInstance, DIRECTINPUT_VERSION, IID_IDirectInput8W, (void **)&di, 0); int found = 0; if (di) di->EnumDevices(DI8DEVCLASS_GAMECTRL, Found, &found, DIEDFL_ATTACHEDONLY); printf("directinput: %08lx, %d\n", hr, found);
  modules("so far");
  // XInput, as GLFW and SDL ask it, and the newest way there is.
  { struct Pad { DWORD packet; WORD buttons; BYTE lt, rt; SHORT lx, ly, rx, ry; } pad{}; BYTE caps[20];
    HMODULE x = LoadLibraryW(L"XInput1_4.dll"); auto state = (DWORD(WINAPI *)(DWORD, Pad *))GetProcAddress(x, "XInputGetState"); auto can = (DWORD(WINAPI *)(DWORD, DWORD, void *))GetProcAddress(x, "XInputGetCapabilities");
    int low = 99999, high = -99999; DWORD last = 0; for (int i = 0; i < 100; i++) { last = state(0, &pad); if (!last) { low = std::min(low, (int)pad.lx); high = std::max(high, (int)pad.lx); } pump(40); }
    printf("xinput: state %lu, moved %d to %d, can %lx %lx\n", last, low, high, can(0, 0, caps), can(0, 1, caps)); modules("by xinput");
    HMODULE g = LoadLibraryW(L"GameInput.dll"); auto make = (HRESULT(WINAPI *)(void **))GetProcAddress(g, "GameInputCreate"); void *input = 0; if (make) printf("gameinput: %08lx\n", make(&input)); else printf("gameinput: not there\n"); modules("by gameinput"); }
  // Windows.Gaming.Input.
  try { auto t = RawGameController::RawGameControllerAdded([](auto &&, RawGameController const &g) { printf("  added: %ls %04x:%04x\n", g.DisplayName().c_str(), g.HardwareVendorId(), g.HardwareProductId()); });
    auto u = Gamepad::GamepadAdded([](auto &&, Gamepad const &) { printf("  a gamepad was added\n"); });
    pump(6000); printf("gaming input: %u, gamepads %u\n", RawGameController::RawGameControllers().Size(), Gamepad::Gamepads().Size());
    for (auto g : RawGameController::RawGameControllers()) { std::vector<bool> dummy; auto b = std::make_unique<bool[]>(g.ButtonCount()); std::vector<GameControllerSwitchPosition> s(g.SwitchCount()); std::vector<double> x(g.AxisCount()); double low = 9, high = -9; for (int i = 0; i < 40; i++) { g.GetCurrentReading(array_view<bool>(b.get(), g.ButtonCount()), s, x); low = std::min(low, x[0]); high = std::max(high, x[0]); pump(50); } printf("  moved %.2f to %.2f\n", low, high); }
  } catch (hresult_error const &e) { printf("gaming input: %08x %ls\n", (unsigned)e.code().value, e.message().c_str()); }
  modules("by gaming input");
  // As a store app looks for them.
  try { using namespace Windows::Devices; for (USHORT u : {5, 4}) { auto all = Enumeration::DeviceInformation::FindAllAsync(HumanInterfaceDevice::HidDevice::GetDeviceSelector(1, u)).get(); printf("store: %u of usage %u\n", all.Size(), u); for (auto one : all) { auto d = HumanInterfaceDevice::HidDevice::FromIdAsync(one.Id(), Windows::Storage::FileAccessMode::Read).get(); printf("  %ls %s, access %d\n", one.Name().c_str(), d ? "opened" : "not opened", (int)Enumeration::DeviceAccessInformation::CreateFromId(one.Id()).CurrentStatus()); } } }
  catch (hresult_error const &e) { printf("store: %08x %ls\n", (unsigned)e.code().value, e.message().c_str()); }
  modules("in the end");
  return 0;
}
