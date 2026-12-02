// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QByteArray>
#include <wiiform/types.hpp>

namespace priiloader {
  // Encodes the pinned Priiloader 0.10.0 loader.ini layout.
  auto encode_settings(const wiiform::PriiloaderSettings& settings) -> QByteArray;
}
