// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <nandbin.h>
#include <wiiform/types.hpp>

#include <QString>

#include <cstdint>
#include <functional>
#include <span>
#include <vector>

namespace nand_entries {
  // The checked paths of new entries and the clusters their data needs.
  struct Plan {
    std::vector<QString> paths;
    quint64 clusters = 0;
  };

  // Checks new entries against the image before anything is written: valid absolute paths, none
  // existing or repeated, each parent an existing directory or an earlier new one, no data on a
  // directory.
  auto plan(NandBin& nand, std::span<const wiiform::NewEntry> entries) -> Plan;

  // Creates the planned entries; the caller persists the metadata.
  void write(NandBin& nand, std::span<const wiiform::NewEntry> entries, const Plan& plan);

  // Reopens the edited image, authenticates it, and checks every entry's metadata and bytes, then
  // runs `more` on the reopened image.
  void verify(std::span<std::uint8_t> image, std::span<const wiiform::NewEntry> entries, const Plan& plan,
              const std::function<void(NandBin&)>& more = {});

  // Creates the entries in order with exactly their metadata; see wiiform::create_entries.
  // Every check runs before the first write.
  void create(std::span<std::uint8_t> image, std::span<const wiiform::NewEntry> entries);
}
