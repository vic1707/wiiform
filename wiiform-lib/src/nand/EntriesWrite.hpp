// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <wiiform/types.hpp>

#include <cstdint>
#include <span>

namespace nand_entries {
  // Creates the entries in order with exactly their metadata; see wiiform::create_entries.
  // Every check runs before the first write.
  void create(std::span<std::uint8_t> image, std::span<const wiiform::NewEntry> entries);
}
