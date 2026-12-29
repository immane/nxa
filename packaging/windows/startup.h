#pragma once

#include <windows.h>

namespace nxa::desktop {

void PaintStartup(HWND window, const wchar_t* status, bool busy, bool failed, bool preparing);
void AnimateStartup(HWND window);
void PositionStartupButton(HWND window, HWND button);
void DrawStartupButton(const DRAWITEMSTRUCT& item);

}  // namespace nxa::desktop
