// SPDX-License-Identifier: GPL-3.0-or-later
#include <EntriesWrite.hpp>
#include <Support.hpp>
#include <TitleDataWrite.hpp>
#include <WorkingImage.hpp>
#include <tools.h>
#include <uidmap.h>

#include <string>
#include <vector>

namespace {
  constexpr quint64 cluster_size = 0x4000;
  // Large enough for every title a NAND can hold.
  constexpr quint64 uid_map_limit = 1024 * 1024;
  constexpr auto read_write = wiiform::Access::read_write;
  constexpr auto read_only = wiiform::Access::read;
  constexpr auto no_access = wiiform::Access::none;

  auto hex8(quint32 value) -> std::string { return QString("%1").arg(value, 8, 16, QChar('0')).toStdString(); }

  auto clusters_for(quint64 bytes) -> quint64 { return (bytes + cluster_size - 1) / cluster_size; }
}

namespace title_data {
  void install(std::span<std::uint8_t> image, std::uint64_t title_id, std::uint16_t group_id,
               std::span<const wiiform::NewEntry> data_entries) {
    working_image::Image working(image);
    auto& nand = working.nand;
    const auto high = "/title/" + hex8(quint32(title_id >> 32));
    const auto base = high + "/" + hex8(quint32(title_id));
    require(!working_image::find_path(nand, QString::fromStdString(base)),
            "The title's folder already exists: " + base);

    const auto uid_bytes = working_image::read_authenticated_file(nand, "/sys/uid.sys", uid_map_limit);
    UIDmap uid_map(uid_bytes);
    require(uid_map.Check(), "The NAND's uid.sys is not valid");
    const auto uid = uid_map.GetUid(title_id);
    require(uid != 0, "Cannot assign the title a uid");
    const auto new_uid_bytes = uid_map.Data();

    // Folders and owners as IOS makes them for a disc title (Dolphin ESCore::CreateTitleDirectories):
    // the title and content folders belong to the kernel, the data folder to the title.
    std::vector<std::string> paths;
    std::vector<wiiform::NewEntry> entries;
    const auto folder = [&](std::string path, std::uint32_t owner_uid, std::uint16_t owner_gid,
                            wiiform::Access group, wiiform::Access other) {
      paths.push_back(std::move(path));
      entries.push_back({{}, owner_uid, owner_gid, true, read_write, group, other, {}});
    };
    if (!working_image::find_path(nand, QString::fromStdString(high))) folder(high, 0, 0, read_write, read_only);
    folder(base, 0, 0, read_write, read_only);
    folder(base + "/content", 0, 0, read_write, no_access);
    folder(base + "/data", uid, group_id, no_access, no_access);
    for (const auto& entry : data_entries) {
      require(!entry.path.starts_with('/'), "A title data path must be relative: " + std::string(entry.path));
      paths.push_back(base + "/data/" + std::string(entry.path));
      auto owned = entry;
      owned.uid = uid;
      owned.gid = group_id;
      entries.push_back(owned);
    }
    for (std::size_t i = 0; i < entries.size(); ++i) entries[i].path = paths[i];

    const auto planned = nand_entries::plan(nand, entries);
    const auto uid_entry = working_image::find_path(nand, "/sys/uid.sys");
    require(uid_entry && uid_entry->IsFile(), "The NAND has no uid.sys");
    const auto old_uid_clusters = quint64(nand.GetFatsForFile(uid_entry->index).size());
    const auto new_uid_clusters = clusters_for(quint64(new_uid_bytes.size()));
    const auto uid_growth = new_uid_clusters > old_uid_clusters ? new_uid_clusters - old_uid_clusters : 0;
    working_image::require_capacity(nand, working.layout.orphan_entries, int(entries.size()),
                                    planned.clusters + uid_growth);

    require(nand.SetData("/sys/uid.sys", new_uid_bytes), "Cannot write the NAND's uid.sys");
    nand_entries::write(nand, entries, planned);
    require(nand.WriteMetaData(), "Cannot persist the title's data");

    nand_entries::verify(image, entries, planned, [&](NandBin& reopened) {
      require(working_image::read_authenticated_file(reopened, "/sys/uid.sys", uid_map_limit) == new_uid_bytes,
              "The NAND's uid.sys readback differs from the update");
    });
  }
}
