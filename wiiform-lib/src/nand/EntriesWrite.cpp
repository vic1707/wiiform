// SPDX-License-Identifier: GPL-3.0-or-later
#include <EntriesWrite.hpp>
#include <Support.hpp>
#include <WorkingImage.hpp>
#include <tools.h>

#include <QStringList>
#include <algorithm>
#include <set>
#include <string>

namespace {
  constexpr quint64 cluster_size = 0x4000;
  // The longest name the file system stores.
  constexpr int name_limit = 12;

  auto path_of(const wiiform::NewEntry& entry) -> QString {
    const auto path = QString::fromUtf8(entry.path.data(), int(entry.path.size()));
    const auto names = path.split('/');
    bool valid = path.startsWith('/') && names.size() > 1;
    for (int i = 1; valid && i < int(names.size()); ++i) {
      const auto& name = names[i];
      valid = !name.isEmpty() && name != "." && name != ".." && name.size() <= name_limit;
      for (const auto character : name) valid = valid && character.unicode() > 0x20 && character.unicode() < 0x7f;
    }
    require(valid, "NAND entry path must be absolute, with names of 1 to 12 printable ASCII characters: " +
                       std::string(entry.path));
    return path;
  }

  auto parent_of(const QString& path) -> QString {
    const auto slash = path.lastIndexOf('/');
    return slash == 0 ? QStringLiteral("/") : path.left(slash);
  }

  auto bits(wiiform::Access access) -> quint8 { return quint8(access) & 3; }

  auto mode(const wiiform::NewEntry& entry) -> quint8 {
    return NAND_ATTR(entry.directory ? NAND_DIR : NAND_FILE, bits(entry.owner), bits(entry.group),
                     bits(entry.other));
  }

  auto bytes(const wiiform::NewEntry& entry) -> QByteArray {
    return QByteArray(reinterpret_cast<const char*>(entry.data.data()), int(entry.data.size()));
  }
}

namespace nand_entries {
  auto plan(NandBin& nand, std::span<const wiiform::NewEntry> entries) -> Plan {
    Plan planned;
    std::set<QString> new_directories;
    for (const auto& entry : entries) {
      const auto path = path_of(entry);
      const auto where = std::string(entry.path);
      require(!working_image::find_path(nand, path) &&
                  std::find(planned.paths.begin(), planned.paths.end(), path) == planned.paths.end(),
              "NAND entry already exists: " + where);
      const auto parent = parent_of(path);
      const auto existing = working_image::find_path(nand, parent);
      require((existing && existing->IsDir()) || new_directories.contains(parent),
              "NAND entry needs its parent directory first: " + where);
      require(!entry.directory || entry.data.empty(), "NAND directory cannot have data: " + where);
      require(entry.data.size() <= 0x7fffffff, "NAND file is too large: " + where);
      if (entry.directory) new_directories.insert(path);
      planned.clusters += (entry.data.size() + cluster_size - 1) / cluster_size;
      planned.paths.push_back(path);
    }
    return planned;
  }

  void write(NandBin& nand, std::span<const wiiform::NewEntry> entries, const Plan& planned) {
    for (std::size_t i = 0; i < entries.size(); ++i) {
      const auto& entry = entries[i];
      const auto id = nand.CreateEntry(planned.paths[i], entry.uid, entry.gid,
                                       entry.directory ? NAND_DIR : NAND_FILE, bits(entry.owner),
                                       bits(entry.group), bits(entry.other));
      require(id != 0, "Cannot create NAND entry " + std::string(entry.path));
      if (!entry.directory)
        require(nand.SetData(id, bytes(entry)), "Cannot write NAND file " + std::string(entry.path));
    }
  }

  void verify(std::span<std::uint8_t> image, std::span<const wiiform::NewEntry> entries, const Plan& planned,
              const std::function<void(NandBin&)>& more) {
    const auto layout = inspect::validate_layout(image, false);
    nand_buffer::Device device{std::span<const std::uint8_t>(image)};
    NandBin reopened;
    require(reopened.SetDevice(&device) && reopened.InitNand() && reopened.CheckHmacMeta(layout.active_metadata),
            "Cannot authenticate the edited NAND buffer");
    for (std::size_t i = 0; i < entries.size(); ++i) {
      const auto& entry = entries[i];
      const auto where = std::string(entry.path);
      const auto found = working_image::find_path(reopened, planned.paths[i]);
      require(found && found->attr == mode(entry) && found->wtf == 0 && found->uid == entry.uid &&
                  found->gid == entry.gid,
              "NAND entry metadata differs from the request: " + where);
      if (entry.directory) continue;
      require(working_image::read_authenticated_file(reopened, found, entry.data.size()) == bytes(entry),
              "NAND file readback differs from the requested bytes: " + where);
      working_image::check_file_ecc(reopened, found->index, where.c_str());
    }
    if (more) more(reopened);
  }

  void create(std::span<std::uint8_t> image, std::span<const wiiform::NewEntry> entries) {
    working_image::Image working(image);
    auto& nand = working.nand;
    const auto planned = plan(nand, entries);
    working_image::require_capacity(nand, working.layout.orphan_entries, int(entries.size()), planned.clusters);
    write(nand, entries, planned);
    require(nand.WriteMetaData(), "Cannot persist the new NAND entries");
    verify(image, entries, planned);
  }
}
