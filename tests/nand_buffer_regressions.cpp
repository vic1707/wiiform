// SPDX-License-Identifier: GPL-3.0-or-later
#include <CiosBuild.hpp>
#include <Factory.hpp>
#include <Layout.hpp>
#include <Titles.hpp>
#include <PriiloaderHacks.hpp>
#include <Titles.hpp>
#include <WorkingImage.hpp>
#include <tiktmd.h>
#include <tools.h>
#include <wiiform/write.hpp>

#include <QCoreApplication>
#include <QCryptographicHash>
#include <QDir>
#include <QFile>
#include <QTemporaryDir>
#include <uidmap.h>
#include <algorithm>
#include <array>
#include <string>
#include <tuple>
#include <future>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <vector>

namespace {
  constexpr quint64 wad_title_id = 0x0001000148414243ull;
  constexpr quint16 wad_title_version = 17;
  constexpr quint64 nand_file_size = wiiform::nand_size;

  void check(bool value, const char* message) {
    if (!value) throw std::runtime_error(message);
  }

  template<class Operation>
  void rejects(Operation operation, const char* expected_text) {
    try {
      operation();
    } catch (const std::exception& error) {
      check(std::string(error.what()).find(expected_text) != std::string::npos, error.what());
      return;
    }
    throw std::runtime_error("Expected the native NAND operation to reject the request");
  }

  auto round_up(quint64 size, quint64 alignment) -> quint64 {
    return (size + alignment - 1) & ~(alignment - 1);
  }

  void put32(QByteArray& bytes, int offset, quint32 value) {
    qToBigEndian<quint32>(value, reinterpret_cast<uchar*>(bytes.data() + offset));
  }

  void put64(QByteArray& bytes, int offset, quint64 value) {
    qToBigEndian<quint64>(value, reinterpret_cast<uchar*>(bytes.data() + offset));
  }

  auto make_wad(char content_byte = 'w', quint16 version = wad_title_version,
                quint64 title_id = wad_title_id, quint16 content_type = 1,
                quint16 content_index = 7,
                const QByteArray& first_content = {}, quint8 tmd_marker = 0) -> QByteArray {
    QByteArray content(2 * 1024 * 1024, content_byte);
    if (!first_content.isEmpty()) {
      check(first_content.size() <= content.size(), "Synthetic first content header is too large");
      content.replace(0, first_content.size(), first_content);
    }
    QByteArray tmd(0x1e4 + 0x24, '\0');
    put32(tmd, 0, ES_SIG_RSA2048);
    tmd[0x183] = static_cast<char>(tmd_marker);
    put64(tmd, 0x18c, title_id);
    qToBigEndian<quint16>(version, reinterpret_cast<uchar*>(tmd.data() + 0x1dc));
    qToBigEndian<quint16>(1, reinterpret_cast<uchar*>(tmd.data() + 0x1de));
    auto* record = reinterpret_cast<uchar*>(tmd.data() + 0x1e4);
    qToBigEndian<quint32>(0x40, record);
    qToBigEndian<quint16>(content_index, record + 4);
    qToBigEndian<quint16>(content_type, record + 6);
    qToBigEndian<quint64>(content.size(), record + 8);
    tmd.replace(0x1f4, 20, GetSha1(content));

    QByteArray ticket(0x2a4, '\0');
    put32(ticket, 0, ES_SIG_RSA2048);
    put64(ticket, 0x1dc, title_id);
    Ticket parsed_ticket(ticket, false);
    Tmd metadata(tmd);
    AesSetKey(parsed_ticket.DecryptedKey());
    const auto encrypted = PaddedByteArray(
        AesEncrypt(metadata.Index(0), PaddedByteArray(content, 0x40)), 0x40);

    const QByteArray certs("synthetic certificate bytes");
    const QByteArray footer("synthetic WAD footer");
    QByteArray header(0x40, '\0');
    put32(header, 0, 0x20);
    put32(header, 4, 0x49730000);
    put32(header, 8, certs.size());
    put32(header, 0x10, ticket.size());
    put32(header, 0x14, tmd.size());
    put32(header, 0x18, encrypted.size());
    put32(header, 0x1c, footer.size());
    return header + PaddedByteArray(certs, 0x40) + PaddedByteArray(ticket, 0x40) +
           PaddedByteArray(tmd, 0x40) + encrypted + footer;
  }

  auto make_iosinfo(quint8 base, quint32 version = 11,
                    const QByteArray& name = "d2x", const QByteArray& suffix = "beta3") -> QByteArray {
    QByteArray record(48, '\0');
    put32(record, 0, 0x1ee7c105);
    put32(record, 4, 1);
    put32(record, 8, version);
    put32(record, 12, base);
    record.replace(16, qMin(name.size(), 16), name.left(16));
    record.replace(32, qMin(suffix.size(), 16), suffix.left(16));
    return record;
  }

  auto make_cios_wad(quint8 slot = 249, quint8 base = 56, quint16 revision = 65535,
                     quint8 marker = 0, bool valid_iosinfo = true,
                     const QByteArray& suffix = "beta3") -> QByteArray {
    const auto info = valid_iosinfo ? make_iosinfo(base, 11, "d2x", suffix) : QByteArray(48, '\0');
    return make_wad('c', revision, 0x0000000100000000ull | slot, 1, 0, info, marker);
  }

  auto wad_bytes(const QByteArray& wad) -> std::span<const std::uint8_t> {
    return {reinterpret_cast<const std::uint8_t*>(wad.constData()),
            static_cast<std::size_t>(wad.size())};
  }

  auto buffer_digest(std::span<const std::uint8_t> image) -> QByteArray {
    return QCryptographicHash::hash(
        QByteArray::fromRawData(reinterpret_cast<const char*>(image.data()),
                                static_cast<int>(image.size())),
        QCryptographicHash::Sha256);
  }

  template<class Operation>
  void rejects_unchanged(std::span<std::uint8_t> image, Operation operation,
                         const char* expected_text, const char* message) {
    const auto before = buffer_digest(image);
    try {
      operation();
    } catch (const std::exception& error) {
      check(std::string(error.what()).find(expected_text) != std::string::npos, error.what());
      check(before == buffer_digest(image), message);
      return;
    }
    throw std::runtime_error("Expected the native cIOS operation to reject the request");
  }

  auto file_digest(const QString& path) -> QByteArray {
    QFile file(path);
    QCryptographicHash hash(QCryptographicHash::Sha256);
    check(file.open(QIODevice::ReadOnly) && hash.addData(&file), "Cannot hash synthetic NAND");
    return hash.result();
  }

  auto read_bytes(const QString& path, quint64 exact_size) -> std::vector<std::uint8_t> {
    QFile file(path);
    check(file.open(QIODevice::ReadOnly) && quint64(file.size()) == exact_size,
          "Synthetic NAND has an unexpected size");
    std::vector<std::uint8_t> result(static_cast<std::size_t>(exact_size));
    quint64 offset = 0;
    while (offset < exact_size) {
      const auto amount = file.read(reinterpret_cast<char*>(result.data() + offset),
                                    static_cast<qint64>(qMin<quint64>(1024 * 1024, exact_size - offset)));
      check(amount > 0, "Cannot read synthetic NAND bytes");
      offset += static_cast<quint64>(amount);
    }
    return result;
  }

  void write_bytes(const QString& path, const QByteArray& bytes) {
    QFile file(path);
    check(file.open(QIODevice::WriteOnly | QIODevice::NewOnly) &&
              file.write(bytes) == bytes.size() && file.flush(),
          "Cannot write generated test fixture");
  }

  void create_near_full_nand(const QString& path) {
    QList<quint16> bad_blocks;
    for (quint16 block = 9; block < 4080; ++block) bad_blocks.append(block);
    NandBin nand;
    UIDmap uid;
    check(nand.CreateNew(path, QByteArray(0x400, '\0'),
                         QByteArray(0x108000, '\xff'), bad_blocks) &&
              initialize_system(nand, uid.Data()) && nand.WriteMetaData(),
          "Cannot construct nearly full synthetic NAND");

    NandBin verify;
    check(verify.SetPath(path) && verify.InitNand(), "Cannot reopen synthetic NAND");
    const auto free_clusters = verify.GetFats().count(0xfffe);
    check(free_clusters > 2 && free_clusters < 64,
          "Near-full synthetic NAND does not have the expected remaining capacity");
  }

  void create_empty_nand(const QString& path) {
    NandBin nand;
    UIDmap uid;
    check(nand.CreateNew(path, QByteArray(0x400, '\0'),
                         QByteArray(0x108000, '\xff')) &&
              initialize_system(nand, uid.Data()) && nand.WriteMetaData(),
          "Cannot construct an empty synthetic NAND");
  }

  // A directory holding more entries than the validator's nesting limit must still be accepted,
  // and the validator must fit on a secondary thread's stack.
  void test_wide_directory_layout(const QString& directory) {
    const auto path = QDir(directory).filePath("wide.bin");
    create_empty_nand(path);
    {
      NandBin nand;
      check(nand.SetPath(path) && nand.InitNand(), "Cannot reopen wide-directory NAND");
      check(nand.CreateEntry("/wide", 0, 0, NAND_DIR, NAND_RW, NAND_RW, 0), "Cannot create wide directory");
      for (int i = 0; i < 300; ++i)
        check(nand.CreateEntry(QString("/wide/%1").arg(i, 8, 16, QChar('0')), 0, 0, NAND_DIR,
                               NAND_RW, NAND_RW, 0),
              "Cannot create wide directory child");
      check(nand.WriteMetaData(), "Cannot flush wide-directory NAND");
    }
    const auto image = read_bytes(path, nand_file_size);
    std::async(std::launch::async, [&] { inspect::validate_layout(image, true); }).get();
  }

  auto make_fixtures(const QString& directory) -> void {
    check(QDir().mkpath(directory), "Cannot create fixture directory");
    const QDir output(directory);
    const auto nand_path = output.filePath("nand.bin");
    const auto wad_path = output.filePath("fixture.wad");
    create_near_full_nand(nand_path);
    const auto wad = make_wad();
    write_bytes(wad_path, wad);
    const auto hash = QCryptographicHash::hash(wad, QCryptographicHash::Sha256).toHex();
    write_bytes(output.filePath("fixture.wad.sha256"), hash + '\n');
  }

  auto make_cios_fixture(const QString& directory) -> void {
    check(QDir().mkpath(directory), "Cannot create cIOS fixture directory");
    const QDir output(directory);
    const auto wad = make_cios_wad();
    write_bytes(output.filePath("cios.wad"), wad);
    write_bytes(output.filePath("cios.wad.sha256"),
                QCryptographicHash::hash(wad, QCryptographicHash::Sha256).toHex() + '\n');
    create_empty_nand(output.filePath("empty-nand.bin"));
  }

  void test_capacity_helpers(std::span<std::uint8_t> image) {
    const auto before = buffer_digest(image);
    {
      working_image::Image working(image);
      const auto free_clusters = working.nand.GetFats().count(0xfffe);
      rejects([&] {
        working_image::require_capacity(working.nand, working.layout.orphan_entries,
                                        0, static_cast<quint64>(free_clusters));
      }, "one cluster is reserved");
      rejects([&] {
        working_image::require_capacity(working.nand, working.layout.orphan_entries,
                                        0x1800, 0);
      }, "FST entries");
    }
    const auto after = buffer_digest(image);
    check(before == after, "Capacity checks changed the NAND buffer");
  }

  void test_wad_rejections(std::span<std::uint8_t> image, const QByteArray& wad) {
    const auto before = buffer_digest(image);
    auto invalid_content = wad;
    // WAD data begins after the aligned header, certificate, ticket, and TMD sections.
    constexpr int content_offset = 0x40 + 0x40 + 0x2c0 + 0x240;
    invalid_content[content_offset + 20] = char(invalid_content.at(content_offset + 20) ^ 1);
    rejects([&] {
      wiiform::install_unsigned_channel(image, wad_bytes(invalid_content));
    }, "WAD content validation failed");
    check(before == buffer_digest(image), "Invalid WAD content changed the NAND buffer");
    rejects([&] {
      wiiform::install_unsigned_channel(image, wad_bytes(wad));
    }, "Insufficient NAND space");
    check(before == buffer_digest(image), "WAD capacity failure changed the NAND buffer");
  }

  void test_ios_wad_policy(std::span<std::uint8_t> image) {
    const auto before = buffer_digest(image);
    const auto ios = make_wad('i', 1034, 0x0000000100000009ull);
    const auto install = [&](const QByteArray& wad) { return wiiform::install_wad(image, wad_bytes(wad)); };
    rejects([&] { install(ios); }, "must be genuinely Nintendo-signed");
    rejects([&] { wiiform::install_unsigned_channel(image, wad_bytes(ios)); }, "downloadable channels only");

    const auto unrelated_channel = make_wad('h', 1, wad_title_id);
    rejects([&] { wiiform::install_homebrew_channel(image, wad_bytes(unrelated_channel)); },
            "not a recognized Homebrew Channel title");
    rejects([&] { install(unrelated_channel); }, "must be genuinely Nintendo-signed");
    rejects([&] { wiiform::install_cios(image, wad_bytes(unrelated_channel), {249, 56, 1, false}); },
            "requested cIOS slot");
    check(before == buffer_digest(image),
          "Rejected non-Homebrew Channel WAD changed the NAND buffer");

    auto vwii = ios;
    constexpr int tmd_offset = 0x40 + 0x40 + 0x2c0;
    vwii[tmd_offset + 0x183] = char(1);
    rejects([&] { install(vwii); }, "vWii WADs are unsupported");

    const auto bootmii = make_wad('i', 65280, 0x00000001000000feull);
    rejects([&] { install(bootmii); }, "IOS slots 3 through 253");
    check(before == buffer_digest(image), "Unsupported IOS WAD changed the NAND buffer");
  }

  void test_priiloader_boot_file(std::span<std::uint8_t> image) {
    const auto before = buffer_digest(image);
    // One 0x20-byte text section right after the header, loaded and entered at 0x80004000.
    QByteArray dol(0x120, '\0');
    const auto set = [&](int offset, quint32 value) {
      qToBigEndian(value, reinterpret_cast<uchar*>(dol.data() + offset));
    };
    set(0x00, 0x100), set(0x48, 0x80004000), set(0x90, 0x20), set(0xe0, 0x80004000);
    const auto install = [&](const QByteArray& file) {
      wiiform::install_priiloader_boot_file(image, wad_bytes(file), true);
    };
    rejects([&] { install(dol.left(0x100)); }, "unsupported size");
    auto truncated = dol;
    truncated.chop(1);
    rejects([&] { install(truncated); }, "not a valid DOL");
    auto no_entry = dol;
    no_entry.replace(0xe0, 4, QByteArray(4, '\0'));
    rejects([&] { install(no_entry); }, "not a valid DOL");
    rejects([&] { install(dol); }, "Priiloader preparation needs a stock System Menu");
    rejects([&] { wiiform::set_rvloader_vga(image, true); }, "Priiloader preparation needs a stock System Menu");
    check(before == buffer_digest(image), "Rejected boot file changed the NAND buffer");
  }

  // Every hack wiiform offers exists in the pinned definitions for each 4.3 menu.
  void test_priiloader_hacks() {
    QFile file("wiiform-cli/assets/priiloader/hacks_hash.ini");
    check(file.open(QIODevice::ReadOnly), "Cannot read the bundled hacks_hash.ini");
    const auto ini = file.readAll();
    const std::span<const std::uint8_t> definitions(reinterpret_cast<const std::uint8_t*>(ini.constData()),
                                                    static_cast<std::size_t>(ini.size()));
    constexpr int hack_count = 27;
    for (const int menu : {512, 513, 514}) {
      for (int index = 0; index < hack_count; ++index) {
        const std::array hack{static_cast<wiiform::Hack>(index)};
        const auto files = priiloader::prepare_hacks(definitions, menu, hack);
        const auto message = "Hack " + std::to_string(index) + " enables nothing on menu " + std::to_string(menu);
        check(files.states.count(char(1)) >= 1, message.c_str());
      }
    }
    rejects([&] {
      priiloader::prepare_hacks(definitions, 514, std::array{static_cast<wiiform::Hack>(hack_count)});
    }, "Unsupported Priiloader hack");
  }

  // A synthetic IOS56 job: a 64-byte local content 0, a boot kernel and two shared modules.
  auto base_ios_job() -> ValidatedTitleJob {
    const QList<std::tuple<quint32, quint16, QByteArray>> contents{
        {0x1f, 1, QByteArray(0x40, '\0')}, {0x10, 0x8001, QByteArray("kernel")},
        {0x11, 0x8001, QByteArray("stock ehci")}, {0x12, 0x8001, QByteArray("other")}};
    QByteArray tmd(0x1e4 + contents.size() * 0x24, '\0');
    put32(tmd, 0, ES_SIG_RSA2048);
    put64(tmd, 0x18c, 0x0000000100000038ull);
    qToBigEndian<quint16>(5661, reinterpret_cast<uchar*>(tmd.data() + 0x1dc));
    qToBigEndian<quint16>(quint16(contents.size()), reinterpret_cast<uchar*>(tmd.data() + 0x1de));
    qToBigEndian<quint16>(1, reinterpret_cast<uchar*>(tmd.data() + 0x1e0));
    NusJob job;
    job.tid = 0x0000000100000038ull;
    job.version = 5661;
    job.decrypt = true;
    QList<QByteArray> data;
    for (int index = 0; index < contents.size(); ++index) {
      const auto& [cid, type, bytes] = contents[index];
      auto* record = reinterpret_cast<uchar*>(tmd.data() + 0x1e4 + index * 0x24);
      qToBigEndian<quint32>(cid, record);
      qToBigEndian<quint16>(quint16(index), record + 4);
      qToBigEndian<quint16>(type, record + 6);
      qToBigEndian<quint64>(quint64(bytes.size()), record + 8);
      tmd.replace(0x1e4 + index * 0x24 + 16, 20, GetSha1(bytes));
      data << bytes;
    }
    QByteArray ticket(0x2a4, '\0');
    put32(ticket, 0, ES_SIG_RSA2048);
    put64(ticket, 0x1dc, job.tid);
    job.data << tmd << ticket << data;
    return validate_title(std::move(job), "Synthetic base IOS is inconsistent");
  }

  void test_cios_build() {
    // d2x's IOSINFO header: magic, header version, cIOS version, base, "d2x".
    const std::array<std::uint8_t, 20> iosinfo{0x1e, 0xe7, 0xc1, 0x05, 0, 0, 0, 1, 0, 0, 0, 11,
                                               0, 0, 0, 56, 'd', '2', 'x', 0};
    const std::array<std::uint8_t, 20> zeros{};
    const std::array<std::uint8_t, 4> ehci{'E', 'H', 'C', 'I'};
    const std::array<std::uint8_t, 2> es{'E', 'S'};
    const std::array patches{wiiform::ContentPatch{0x1f, 0, zeros, iosinfo}};
    const std::array modules{wiiform::AddedModule{0x25, 2, ehci}, wiiform::AddedModule{0x26, -1, es}};
    const wiiform::CiosBuild build{5661, {249, 56, 65535, false}, patches, modules};

    const auto built = cios_build::derive(base_ios_job(), build);
    const auto& job = built.get();
    Tmd tmd(job.data[0]);
    check(job.tid == 0x00000001000000f9ull && tmd.Version() == 65535, "Built cIOS has the wrong slot or revision");
    const std::array<std::pair<const char*, quint16>, 6> expected{
        {{"0000001f", 1}, {"00000010", 0x8001}, {"00000025", 1}, {"00000012", 0x8001}, {"00000011", 0x8001},
         {"00000026", 1}}};
    check(tmd.Count() == expected.size(), "Built cIOS has the wrong content count");
    for (quint16 index = 0; index < expected.size(); ++index)
      check(tmd.Cid(index) == expected[index].first && tmd.Type(index) == expected[index].second &&
                tmd.Index(index) == index,
            "Built cIOS contents are out of order");
    check(tmd.BootIndex() == 1, "Built cIOS lost its boot content");
    check(job.data[2].left(20) == QByteArray(reinterpret_cast<const char*>(iosinfo.data()), 20) &&
              job.data[4] == "EHCI" && job.data[6] == "stock ehci",
          "Built cIOS contents differ from the map");

    const std::array<std::uint8_t, 20> wrong{1};
    const std::array mismatched{wiiform::ContentPatch{0x1f, 0, wrong, iosinfo}};
    rejects([&] { cios_build::derive(base_ios_job(), {5661, {249, 56, 65535, false}, mismatched, modules}); },
            "does not hold the bytes");
    rejects([&] { cios_build::derive(base_ios_job(), {5662, {249, 56, 65535, false}, patches, modules}); },
            "does not match the d2x map");
  }

  // A BootMii-as-IOS title: IOS254, one local content, "BM" in the TMD.
  auto bootmii_tmd(quint64 title_id, const QList<QByteArray>& contents, bool marker) -> QByteArray {
    QByteArray tmd(0x1e4 + contents.size() * 0x24, '\0');
    put32(tmd, 0, ES_SIG_RSA2048);
    put64(tmd, 0x18c, title_id);
    qToBigEndian<quint16>(65281, reinterpret_cast<uchar*>(tmd.data() + 0x1dc));
    qToBigEndian<quint16>(quint16(contents.size()), reinterpret_cast<uchar*>(tmd.data() + 0x1de));
    if (marker) tmd.replace(0x1b2, 2, "BM");
    for (int index = 0; index < contents.size(); ++index) {
      auto* record = reinterpret_cast<uchar*>(tmd.data() + 0x1e4 + index * 0x24);
      qToBigEndian<quint32>(quint32(index), record);
      qToBigEndian<quint16>(quint16(index), record + 4);
      qToBigEndian<quint16>(1, record + 6);
      qToBigEndian<quint64>(quint64(contents[index].size()), record + 8);
      tmd.replace(0x1e4 + index * 0x24 + 16, 20, GetSha1(contents[index]));
    }
    return tmd;
  }

  void test_bootmii_ios_refusals(std::span<std::uint8_t> image) {
    check(wiiform::has_bootmii_marker(bootmii_tmd(wiiform::bootmii_ios_title_id, {"x"}, true)) &&
              !wiiform::has_bootmii_marker(bootmii_tmd(wiiform::bootmii_ios_title_id, {"x"}, false)) &&
              !wiiform::has_bootmii_marker(QByteArray(0x1b3, 'B')),
          "BootMii marker detection is wrong");
    const auto before = buffer_digest(image);
    QByteArray ticket(0x2a4, '\0');
    put32(ticket, 0, ES_SIG_RSA2048);
    put64(ticket, 0x1dc, wiiform::bootmii_ios_title_id);
    const QByteArray content("bootmii loader");
    const auto install = [&](const QByteArray& tmd, const QByteArray& bytes) {
      wiiform::install_bootmii_ios(image, wad_bytes(tmd), wad_bytes(ticket), wad_bytes(bytes));
    };
    rejects([&] { install(bootmii_tmd(wiiform::bootmii_ios_title_id, {content}, false), content); },
            "not BootMii as IOS");
    rejects([&] { install(bootmii_tmd(wiiform::bootmii_ios_title_id, {content, content}, true), content); },
            "IOS254 with one content");
    rejects([&] { install(bootmii_tmd(0x00000001000000fdull, {content}, true), content); },
            "IOS254 with one content");
    rejects([&] { install(bootmii_tmd(wiiform::bootmii_ios_title_id, {content}, true), "tampered"); },
            "inconsistent");
    check(before == buffer_digest(image), "A refused BootMii IOS changed the NAND buffer");
  }

  void test_create_entries(const QString& temporary_path) {
    const auto nand_path = QDir(temporary_path).filePath("entries-nand.bin");
    create_empty_nand(nand_path);
    auto image = read_bytes(nand_path, nand_file_size);
    using wiiform::Access;
    std::vector<std::uint8_t> big(0x9000);
    for (std::size_t i = 0; i < big.size(); ++i) big[i] = std::uint8_t(i * 7);
    const std::vector<std::uint8_t> small{1, 2, 3};
    const std::vector<wiiform::NewEntry> entries{
        {"/shared2/x", 0x1000, 1, true, Access::read_write, Access::read_write, Access::read_write, {}},
        {"/shared2/x/sub", 0x1000, 1, true, Access::read_write, Access::read, Access::none, {}},
        {"/shared2/x/sub/big.bin", 0x1000, 1, false, Access::read_write, Access::read_write, Access::read, big},
        {"/shared2/x/small.bin", 12, 12, false, Access::read, Access::none, Access::none, small},
    };
    wiiform::create_entries(image, entries);
    {
      working_image::Image working(image);
      const auto big_entry = working_image::find_path(working.nand, "/shared2/x/sub/big.bin");
      check(big_entry && big_entry->uid == 0x1000 && big_entry->gid == 1 &&
                big_entry->attr == NAND_ATTR(NAND_FILE, NAND_RW, NAND_RW, NAND_READ),
            "A created file has the wrong metadata");
      check(working_image::read_authenticated_file(working.nand, big_entry, big.size()) ==
                QByteArray(reinterpret_cast<const char*>(big.data()), int(big.size())),
            "A created multi-cluster file reads back different bytes");
      const auto sub = working_image::find_path(working.nand, "/shared2/x/sub");
      check(sub && sub->IsDir() && sub->attr == NAND_ATTR(NAND_DIR, NAND_RW, NAND_READ, 0),
            "A created directory has the wrong metadata");
      const auto owned = working_image::find_path(working.nand, "/shared2/x/small.bin");
      check(owned && owned->uid == 12 && owned->gid == 12 && owned->size == 3,
            "A created file has the wrong owner or size");
    }

    const auto refused = [&](std::vector<wiiform::NewEntry> request, const char* text) {
      rejects_unchanged(image, [&] { wiiform::create_entries(image, request); }, text,
                        "A refused entry changed the NAND buffer");
    };
    const auto file = [&](std::string_view path) {
      return wiiform::NewEntry{path, 0, 0, false, Access::read_write, Access::none, Access::none, small};
    };
    const auto directory = [](std::string_view path) {
      return wiiform::NewEntry{path, 0, 0, true, Access::read_write, Access::none, Access::none, {}};
    };
    refused({file("/shared2/x/small.bin")}, "already exists");
    refused({file("/shared2/y"), file("/shared2/y")}, "already exists");
    refused({file("/shared2/missing/a")}, "parent directory first");
    refused({file("/shared2/x/small.bin/a")}, "parent directory first");
    refused({file("/shared2/new"), file("/shared2/x/small.bin")}, "already exists");
    for (const auto* path : {"shared2/a", "/shared2//a", "/shared2/a/", "/shared2/..", "/shared2/thirteen_long"})
      refused({file(path)}, "names of 1 to 12");
    auto with_data = directory("/shared2/d");
    with_data.data = small;
    refused({with_data}, "cannot have data");
    // A directory listed later does not count as the parent of an earlier entry.
    refused({file("/shared2/later/a"), directory("/shared2/later")}, "parent directory first");
  }

  void test_install_title_data(const QString& temporary_path) {
    const auto nand_path = QDir(temporary_path).filePath("title-data-nand.bin");
    create_empty_nand(nand_path);
    auto image = read_bytes(nand_path, nand_file_size);
    using wiiform::Access;
    constexpr std::uint64_t title_id = 0x00010000'524d4350ULL;  // RMCP
    constexpr std::uint16_t group_id = 0x3031;                   // maker 01
    std::vector<std::uint8_t> save(0x5000);
    for (std::size_t i = 0; i < save.size(); ++i) save[i] = std::uint8_t(i * 13);
    const std::vector<std::uint8_t> banner{9, 8, 7};
    const std::vector<wiiform::NewEntry> entries{
        {"banner.bin", 0, 0, false, Access::read_write, Access::read_write, Access::none, banner},
        {"dir", 7, 7, true, Access::read_write, Access::read_write, Access::read_write, {}},
        {"dir/rksys.dat", 7, 7, false, Access::read_write, Access::read, Access::none, save},
    };
    wiiform::install_title_data(image, title_id, group_id, entries);
    {
      working_image::Image working(image);
      auto& nand = working.nand;
      UIDmap uid_map(working_image::read_authenticated_file(nand, "/sys/uid.sys", 1024 * 1024));
      const auto uid = uid_map.GetUid(title_id, false);
      check(uid != 0, "The title has no uid.sys entry");
      const auto expect = [&](const QString& path, quint32 owner, quint16 group, quint8 attr, const char* what) {
        const auto found = working_image::find_path(nand, path);
        check(found && found->uid == owner && found->gid == group && found->attr == attr, what);
      };
      expect("/title/00010000", 0, 0, NAND_ATTR(NAND_DIR, NAND_RW, NAND_RW, NAND_READ),
             "The title-type folder has the wrong metadata");
      expect("/title/00010000/524d4350", 0, 0, NAND_ATTR(NAND_DIR, NAND_RW, NAND_RW, NAND_READ),
             "The title folder has the wrong metadata");
      expect("/title/00010000/524d4350/content", 0, 0, NAND_ATTR(NAND_DIR, NAND_RW, NAND_RW, 0),
             "The content folder has the wrong metadata");
      expect("/title/00010000/524d4350/data", uid, group_id, NAND_ATTR(NAND_DIR, NAND_RW, 0, 0),
             "The data folder has the wrong metadata");
      expect("/title/00010000/524d4350/data/banner.bin", uid, group_id, NAND_ATTR(NAND_FILE, NAND_RW, NAND_RW, 0),
             "A save file does not belong to the title");
      expect("/title/00010000/524d4350/data/dir", uid, group_id, NAND_ATTR(NAND_DIR, NAND_RW, NAND_RW, NAND_RW),
             "A save folder does not belong to the title");
      expect("/title/00010000/524d4350/data/dir/rksys.dat", uid, group_id,
             NAND_ATTR(NAND_FILE, NAND_RW, NAND_READ, 0), "A save file has the wrong metadata");
      check(working_image::read_authenticated_file(nand, "/title/00010000/524d4350/data/dir/rksys.dat",
                                                   save.size()) ==
                QByteArray(reinterpret_cast<const char*>(save.data()), int(save.size())),
            "A save file reads back different bytes");
    }

    const auto refused = [&](std::uint64_t title, std::vector<wiiform::NewEntry> request, const char* text) {
      rejects_unchanged(image, [&] { wiiform::install_title_data(image, title, group_id, request); }, text,
                        "A refused title data install changed the NAND buffer");
    };
    const auto file = [&](std::string_view path) {
      return wiiform::NewEntry{path, 0, 0, false, Access::read_write, Access::none, Access::none, banner};
    };
    refused(title_id, {file("banner.bin")}, "folder already exists");
    refused(0x00010000'52534245ULL, {file("/banner.bin")}, "must be relative");
    refused(0x00010000'52534245ULL, {file("thirteen_long")}, "names of 1 to 12");
    refused(0x00010000'52534245ULL, {file("missing/a")}, "parent directory first");
    const auto free_clusters = [&] {
      working_image::Image working(image);
      return working.nand.GetFats().count(0xfffe);
    }();
    const std::vector<std::uint8_t> too_big(std::size_t(free_clusters) * 0x4000);
    refused(0x00010000'52534245ULL,
            {{"big", 0, 0, false, Access::read_write, Access::none, Access::none, too_big}},
            "Insufficient NAND space");
  }

  void test_entry_capacity(std::span<std::uint8_t> image) {
    const auto free_clusters = [&] {
      working_image::Image working(image);
      return working.nand.GetFats().count(0xfffe);
    }();
    std::vector<std::uint8_t> too_big(std::size_t(free_clusters) * 0x4000);
    const std::vector<wiiform::NewEntry> request{
        {"/shared2/big", 0, 0, false, wiiform::Access::read_write, wiiform::Access::none,
         wiiform::Access::none, too_big}};
    rejects_unchanged(image, [&] { wiiform::create_entries(image, request); }, "Insufficient NAND space",
                      "A refused entry changed the NAND buffer");
  }

  void test_wad_installation(const QString& temporary_path) {
    const auto nand_path = QDir(temporary_path).filePath("empty-nand.bin");
    create_empty_nand(nand_path);
    auto image = read_bytes(nand_path, nand_file_size);
    const auto wad = make_wad();
    const auto install = [&](const QByteArray& package) {
      return wiiform::install_unsigned_channel(image, wad_bytes(package));
    };

    const auto installed = install(wad);
    check(installed.title_id == wad_title_id && installed.version == wad_title_version &&
              !installed.already_present,
          "Fresh WAD install returned the wrong title identity or outcome");
    const auto installed_hash = buffer_digest(image);

    const auto matched = install(wad);
    check(matched.title_id == wad_title_id && matched.version == wad_title_version &&
              matched.already_present,
          "Exact WAD reapplication was not reported as already installed");
    check(installed_hash == buffer_digest(image), "Exact WAD reapplication changed the NAND buffer");

    const auto conflicting_wad = make_wad('x');
    const auto before_conflict = buffer_digest(image);
    rejects([&] {
      install(conflicting_wad);
    }, "Installed title conflicts with WAD title metadata");
    check(before_conflict == buffer_digest(image),
          "Conflicting WAD changed the NAND buffer");

    const auto version_conflict = make_wad('w', wad_title_version + 1);
    rejects([&] { install(version_conflict); }, "Installed title conflicts with WAD title metadata");
    check(before_conflict == buffer_digest(image),
          "Title-version conflict changed the NAND buffer");

    {
      working_image::Image working(image);
      check(working.nand.SetData("/title/00010001/48414243/content/00000040.app",
                                 QByteArray(2 * 1024 * 1024, 'x')) &&
                working.nand.WriteMetaData(),
            "Cannot corrupt installed title content");
    }
    const auto before_corrupt_content = buffer_digest(image);
    rejects([&] { install(wad); }, "Installed title content conflicts with WAD");
    check(before_corrupt_content == buffer_digest(image),
          "Corrupt installed title content changed during reapplication");

    {
      working_image::Image working(image);
      check(working.nand.Delete("/title/00010001/48414243/content/00000040.app") &&
                working.nand.WriteMetaData(),
            "Cannot make an incomplete installed WAD fixture");
    }
    const auto before_incomplete = buffer_digest(image);
    rejects([&] {
      install(wad);
    }, "Installed title is incomplete or inconsistent with WAD");
    check(before_incomplete == buffer_digest(image), "Incomplete WAD reapplication changed the NAND buffer");
  }

  void test_shared_wad_matching(const QString& temporary_path) {
    const auto nand_path = QDir(temporary_path).filePath("shared-empty-nand.bin");
    create_empty_nand(nand_path);
    auto image = read_bytes(nand_path, nand_file_size);
    constexpr quint64 first_title_id = 0x0001000148414244ull;
    constexpr quint64 second_title_id = 0x0001000148414245ull;
    const auto first_wad = make_wad('s', wad_title_version, first_title_id, 0x8001);
    const auto second_wad = make_wad('s', wad_title_version, second_title_id, 0x8001);
    const auto install = [&](const QByteArray& wad) {
      return wiiform::install_unsigned_channel(image, wad_bytes(wad));
    };

    check(!install(first_wad).already_present && !install(second_wad).already_present,
          "Shared WAD fixtures did not install");
    const auto before_match = buffer_digest(image);
    const auto matched = install(second_wad);
    check(matched.title_id == second_title_id && matched.already_present,
          "A title using shared content was not recognized as already installed");
    check(before_match == buffer_digest(image),
          "Shared-content WAD reapplication changed the NAND buffer");

    {
      working_image::Image working(image);
      check(working.nand.SetData("/shared1/00000000.app", QByteArray(2 * 1024 * 1024, 'x')) &&
                working.nand.WriteMetaData(),
            "Cannot corrupt shared-content fixture");
    }
    const auto before_corrupt = buffer_digest(image);
    rejects([&] { install(second_wad); }, "Installed title content conflicts with WAD");
    check(before_corrupt == buffer_digest(image), "Invalid shared content changed during WAD reapplication");
  }

  void test_cios_installation(const QString& temporary_path) {
    const auto nand_path = QDir(temporary_path).filePath("cios-empty-nand.bin");
    create_empty_nand(nand_path);
    auto image = read_bytes(nand_path, nand_file_size);
    const auto wad = make_cios_wad();
    const wiiform::CiosOptions options{249, 56, 65535, false};
    const auto install = [&](const QByteArray& package, const wiiform::CiosOptions& target) {
      return wiiform::install_cios(image, wad_bytes(package), target);
    };

    const auto installed = install(wad, options);
    check(installed.title_id == 0x00000001000000f9ull && installed.version == 65535 &&
              !installed.already_present,
          "Fresh cIOS install returned the wrong title identity or outcome");
    const auto after_install = buffer_digest(image);
    const auto matched = install(wad, options);
    check(matched.title_id == installed.title_id && matched.version == installed.version &&
              matched.already_present,
          "Exact cIOS reapplication was not reported as already installed");
    check(after_install == buffer_digest(image), "Exact cIOS reapplication changed the NAND buffer");

    const auto conflict = make_cios_wad(249, 56, 65535, 0, true, "beta4");
    rejects_unchanged(image, [&] { install(conflict, options); }, "Installed title",
                      "Conflicting cIOS WAD changed the NAND buffer");

    const wiiform::CiosOptions wrong_slot{250, 56, 65535, false};
    rejects_unchanged(image, [&] { install(wad, wrong_slot); },
                      "WAD does not match requested cIOS slot",
                      "Wrong-slot cIOS WAD changed the NAND buffer");
    const wiiform::CiosOptions wrong_base{249, 58, 65535, false};
    rejects_unchanged(image, [&] { install(wad, wrong_base); },
                      "valid d2x IOSINFO header for the requested base",
                      "Wrong-base cIOS WAD changed the NAND buffer");
    const wiiform::CiosOptions wrong_revision{249, 56, 21010, false};
    rejects_unchanged(image, [&] { install(wad, wrong_revision); },
                      "WAD does not match requested cIOS revision",
                      "Wrong-revision cIOS WAD changed the NAND buffer");

    const auto vwii = make_cios_wad(249, 56, 65535, 1);
    rejects_unchanged(image, [&] { install(vwii, options); }, "vWii WADs are unsupported",
                      "vWii cIOS WAD changed the NAND buffer");
    const auto no_iosinfo = make_cios_wad(249, 56, 65535, 0, false);
    rejects_unchanged(image, [&] { install(no_iosinfo, options); },
                      "valid d2x IOSINFO header for the requested base",
                      "cIOS WAD without IOSINFO changed the NAND buffer");

    const wiiform::CiosOptions replace{249, 56, 65535, true};
    rejects_unchanged(image, [&] { install(conflict, replace); },
                      "not an authentic Nintendo title",
                      "Replacing a non-stock cIOS changed the NAND buffer");
  }
}

int main(int argc, char** argv) {
  QCoreApplication app(argc, argv);
  try {
    if (argc == 3 && QString::fromLocal8Bit(argv[1]) == "--make-fixtures") {
      make_fixtures(QString::fromLocal8Bit(argv[2]));
      return 0;
    }
    if (argc == 3 && QString::fromLocal8Bit(argv[1]) == "--make-empty-fixture") {
      create_empty_nand(QString::fromLocal8Bit(argv[2]));
      return 0;
    }
    if (argc == 3 && QString::fromLocal8Bit(argv[1]) == "--make-cios-fixture") {
      make_cios_fixture(QString::fromLocal8Bit(argv[2]));
      return 0;
    }
    check(argc == 1,
          "Usage: nand-buffer-regressions [--make-fixtures DIR] [--make-empty-fixture PATH] "
          "[--make-cios-fixture DIR]");
    std::async(std::launch::async, [] {
      rejects([] { wiiform::remove_title({}, 0); }, "QCoreApplication thread");
    }).get();
    QTemporaryDir temporary(QDir::current().filePath("build/nand-buffer-regressions-XXXXXX"));
    check(temporary.isValid(), "Cannot create buffer regression directory");
    {
      const auto nand_path = QDir(temporary.path()).filePath("nand.bin");
      create_near_full_nand(nand_path);
      auto image = read_bytes(nand_path, nand_file_size);
      test_capacity_helpers(image);
      test_wad_rejections(image, make_wad());
      test_ios_wad_policy(image);
      test_priiloader_boot_file(image);
      test_priiloader_hacks();
      test_cios_build();
      test_bootmii_ios_refusals(image);
      test_entry_capacity(image);
    }
    test_wide_directory_layout(temporary.path());
    test_wad_installation(temporary.path());
    test_create_entries(temporary.path());
    test_install_title_data(temporary.path());
    test_shared_wad_matching(temporary.path());
    test_cios_installation(temporary.path());
    std::cout << "NAND buffer capacity, rejection, and WAD matching checks passed\n";
    return 0;
  } catch (const std::exception& error) {
    std::cerr << "NAND buffer regressions failed: " << error.what() << '\n';
    return 1;
  }
}
