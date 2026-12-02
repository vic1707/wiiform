// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QString>
#include <cstdint>
#include <span>

namespace title_remove {
  // Remove an allowlisted Forecast, News, Shop or Photo Channel title, retaining
  // its data directory, UID record and shared-content map.
  void remove_channel(std::span<std::uint8_t> image, quint64 title_id);
}
