#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include "startup.h"
#include "branding.h"

#include <algorithm>
#include <cmath>

namespace nxa::desktop {
namespace {

constexpr COLORREF kSurface = RGB(20, 23, 25);
constexpr COLORREF kAccent = RGB(102, 225, 164);

struct Layout {
    RECT client{};
    int dpi, x, y, half;

    explicit Layout(HWND window) : dpi(GetDpiForWindow(window)) {
        GetClientRect(window, &client);
        x = client.right / 2;
        y = std::max(px(106), int(client.bottom / 2) - px(12));
        half = std::clamp(x - px(16), 0, px(220));
    }
    int px(int value) const { return MulDiv(value, dpi, 96); }
    RECT track() const {
        const int radius = std::min(half, px(100));
        return {x - radius, y + px(64), x + radius, y + px(67)};
    }
};

void Fill(HDC dc, RECT rect, COLORREF color) {
    SetDCBrushColor(dc, color);
    FillRect(dc, &rect, static_cast<HBRUSH>(GetStockObject(DC_BRUSH)));
}

void Text(HDC dc, RECT box, const wchar_t* text, int height, int weight, COLORREF color) {
    HFONT font = CreateFontW(-height, 0, 0, 0, weight, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                             OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                             DEFAULT_PITCH, L"Segoe UI");
    const auto old = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, color);
    DrawTextW(dc, text, -1, &box, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, old);
    DeleteObject(font);
}

BOOL MotionEnabled() {
    BOOL enabled = TRUE;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &enabled, 0);
    return enabled;
}

}  // namespace

void AnimateStartup(HWND window) {
    if (IsIconic(window) || !IsWindowVisible(window) || !MotionEnabled()) return;
    const RECT track = Layout(window).track();
    InvalidateRect(window, &track, FALSE);
}

void PaintStartup(HWND window, const wchar_t* status, bool busy, bool failed, bool preparing) {
    PAINTSTRUCT paint{};
    HDC dc = BeginPaint(window, &paint);
    const Layout l(window);
    const RECT track = l.track();
    // Timer frames only touch the track, never the full window or text.
    if (!busy || !EqualRect(&paint.rcPaint, &track)) {
        Fill(dc, l.client, kSurface);
        const int size = l.px(72);
        auto icon = static_cast<HICON>(LoadImageW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_NXA),
                                                  IMAGE_ICON, size, size, 0));
        if (icon) {
            DrawIconEx(dc, l.x - size / 2, l.y - l.px(102), icon, size, size, 0, nullptr, DI_NORMAL);
            DestroyIcon(icon);
        }
        auto box = [&](int top, int bottom) -> RECT {
            return {l.x - l.half, l.y + l.px(top), l.x + l.half, l.y + l.px(bottom)};
        };
        Text(dc, box(-22, 22), L"nxa", l.px(32), FW_SEMIBOLD, RGB(244, 247, 246));
        Text(dc, box(28, busy ? 62 : 112), status, l.px(16), FW_NORMAL,
             failed ? RGB(255, 174, 158) : RGB(204, 213, 211));
        if (preparing) {
            Text(dc, box(84, 144), L"First launch may need to download and verify MXC.",
                 l.px(13), FW_NORMAL, RGB(153, 167, 164));
        }
    }
    if (busy) {
        const auto width = track.right - track.left;
        const auto span = width / 4;
        const double position = MotionEnabled()
            ? 0.5 - 0.5 * std::cos((GetTickCount64() % 2000) * 0.003141592653589793)
            : 0.5;
        const LONG start = track.left + static_cast<LONG>((width - span) * position);
        constexpr COLORREF rail = RGB(54, 64, 64);
        Fill(dc, {track.left, track.top, start, track.bottom}, rail);
        Fill(dc, {start, track.top, start + span, track.bottom}, kAccent);
        Fill(dc, {start + span, track.top, track.right, track.bottom}, rail);
    }
    EndPaint(window, &paint);
}

void PositionStartupButton(HWND window, HWND button) {
    const Layout l(window);
    const int half = std::min(l.half, l.px(82));
    MoveWindow(button, l.x - half, l.y + l.px(114), half * 2, l.px(38), TRUE);
}

void DrawStartupButton(const DRAWITEMSTRUCT& item) {
    const auto dc = item.hDC;
    const auto box = item.rcItem;
    Fill(dc, box, kSurface);
    const auto pen = SelectObject(dc, GetStockObject(NULL_PEN));
    const auto brush = SelectObject(dc, GetStockObject(DC_BRUSH));
    SetDCBrushColor(dc, item.itemState & ODS_SELECTED ? RGB(74, 195, 138) : kAccent);
    const Layout l(item.hwndItem);
    RoundRect(dc, 0, 0, box.right, box.bottom, l.px(14), l.px(14));
    SelectObject(dc, brush);
    SelectObject(dc, pen);
    wchar_t label[64]{};
    GetWindowTextW(item.hwndItem, label, 64);
    RECT text = box;
    text.top += l.px(9);
    Text(dc, text, label, l.px(14), FW_SEMIBOLD, kSurface);
    if (item.itemState & ODS_FOCUS) DrawFocusRect(dc, &box);
}

}  // namespace nxa::desktop
