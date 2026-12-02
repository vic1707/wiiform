// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <wiiform/types.hpp>

#include <cstdint>
#include <span>

namespace title_data {
  // Creates a title's folders, its uid.sys entry and the files of its data folder; see
  // wiiform::install_title_data. Every check runs before the first write.
  void install(std::span<std::uint8_t> image, std::uint64_t title_id, std::uint16_t group_id,
               std::span<const wiiform::NewEntry> data_entries);
}
