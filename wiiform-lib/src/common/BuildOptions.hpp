// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <Inspection.hpp>
#include <wiiform/types.hpp>
#include <QStringList>
#include <span>
#include <cstdint>

namespace nand_build {
  struct Profile {
    QString area;
    QByteArray settings;
    QList<quint16> bad_blocks;
  };

  // The setting.txt AREA value of a menu's region.
  auto area(wiiform::Menu menu) -> QString;
  auto resolve_profile(const QByteArray& keys, const wiiform::ConsoleSettings& settings,
                       const wiiform::Sha256& settings_sha256,
                       std::span<const std::uint16_t> bad_blocks, wiiform::Menu menu) -> Profile;
  // The caller has verified the boot area.
  void initialize_image(std::span<std::uint8_t> image, const QByteArray& keys, const QByteArray& boot,
                        const Profile& profile);
} // namespace nand_build
