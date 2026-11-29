using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

[assembly: AssemblyTitle("PMex Başlatıcı")]
[assembly: AssemblyProduct("PMex")]
[assembly: AssemblyDescription("PMex Grafik, Performans, Profil ve Türkçe Dil Seçim Arayüzü")]
[assembly: AssemblyVersion("1.0.0.0")]
[assembly: AssemblyFileVersion("1.0.0.0")]

namespace PMexLauncher
{
    static class Native
    {
        [DllImport("user32.dll")]
        public static extern bool SetProcessDPIAware();
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    class ShellLinkObject { }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    interface IShellLinkW
    {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder file, int max, IntPtr data, uint flags);
        void GetIDList(out IntPtr list);
        void SetIDList(IntPtr list);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder name, int max);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string name);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder dir, int max);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string dir);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder args, int max);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string args);
        void GetHotkey(out short key);
        void SetHotkey(short key);
        void GetShowCmd(out int cmd);
        void SetShowCmd(int cmd);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int max, out int index);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string path, int index);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string path, uint reserved);
        void Resolve(IntPtr window, uint flags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string file);
    }

    class OptionDef
    {
        public string Key;
        public string Label;
        public string DefaultVal;
        public string[] Values;
        public string[] Names;
        public string Hint;

        public OptionDef(string key, string label, string defVal, string[] values, string[] names, string hint)
        {
            Key = key;
            Label = label;
            DefaultVal = defVal;
            Values = values;
            Names = names;
            Hint = hint;
        }
    }

    class Store
    {
        public static readonly string HomeDir = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "PMex"
        );
        public static readonly string IniPath = Path.Combine(HomeDir, "launcher-ui.ini");
        readonly Dictionary<string, string> map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        public static Store Load()
        {
            Store s = new Store();
            try
            {
                if (File.Exists(IniPath))
                {
                    foreach (string raw in File.ReadAllLines(IniPath, Encoding.UTF8))
                    {
                        string line = raw.Trim();
                        if (line.Length == 0 || line.StartsWith("#")) continue;
                        int eq = line.IndexOf('=');
                        if (eq > 0)
                        {
                            s.map[line.Substring(0, eq).Trim()] = line.Substring(eq + 1).Trim();
                        }
                    }
                }
            }
            catch { }
            return s;
        }

        public string Get(string key, string defVal)
        {
            string v;
            return map.TryGetValue(key, out v) && v.Length > 0 ? v : defVal;
        }

        public void Set(string key, string val)
        {
            map[key] = val ?? "";
        }

        public void Save()
        {
            try
            {
                Directory.CreateDirectory(HomeDir);
                List<string> lines = new List<string>();
                foreach (KeyValuePair<string, string> kv in map)
                {
                    lines.Add(kv.Key + "=" + kv.Value.Replace("\r", "").Replace("\n", ""));
                }
                lines.Sort(StringComparer.OrdinalIgnoreCase);
                File.WriteAllLines(IniPath, lines.ToArray(), new UTF8Encoding(false));
            }
            catch { }
        }
    }

    class MainForm : Form
    {
        static readonly Color BgDark = Color.FromArgb(20, 22, 27);
        static readonly Color BgCard = Color.FromArgb(30, 34, 42);
        static readonly Color TextMain = Color.FromArgb(236, 239, 244);
        static readonly Color TextDim = Color.FromArgb(156, 164, 178);
        static readonly Color Accent = Color.FromArgb(240, 148, 46);
        static readonly Color BorderCol = Color.FromArgb(58, 64, 78);

        readonly Store store = Store.Load();
        readonly string binDir;
        readonly string pmexRepo;
        readonly string rootDir;
        readonly OptionDef[] options;
        readonly Dictionary<string, ComboBox> combos = new Dictionary<string, ComboBox>();
        readonly Label hintLabel;
        readonly Label statusLabel;
        bool suppressEvents;

        public MainForm(bool autoPlay)
        {
            binDir = Path.GetDirectoryName(Application.ExecutablePath);
            pmexRepo = Path.GetDirectoryName(binDir);
            rootDir = Path.GetDirectoryName(pmexRepo);

            options = BuildOptions();

            Text = "PMex Başlatıcı — Foxhound Görsel Paket + DLSS FrameGen + Tam Türkçe";
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = BgDark;
            ForeColor = TextMain;
            AutoScaleDimensions = new SizeF(96f, 96f);
            AutoScaleMode = AutoScaleMode.Dpi;

            int padX = 24;
            int width = 660;
            int y = 18;

            Label title = new Label();
            title.Text = "PMex";
            title.Font = new Font("Segoe UI Semibold", 20f);
            title.ForeColor = Accent;
            title.AutoSize = true;
            title.Location = new Point(padX, y);
            Controls.Add(title);

            Label badge = new Label();
            badge.Text = "PMex SSRTGI  •  Foxhound Görsel Yama  •  DLSS FrameGen  •  Tam Türkçe";
            badge.Font = new Font("Segoe UI", 9.5f);
            badge.ForeColor = TextDim;
            badge.AutoSize = true;
            badge.Location = new Point(padX + 90, y + 11);
            Controls.Add(badge);

            y += 48;

            Panel sepTop = new Panel();
            sepTop.BackColor = BorderCol;
            sepTop.Location = new Point(padX, y);
            sepTop.Size = new Size(width, 1);
            Controls.Add(sepTop);
            y += 14;

            Font rowFont = new Font("Segoe UI", 9.5f);
            int labelW = 195;
            int comboW = width - labelW;

            foreach (OptionDef opt in options)
            {
                Label lbl = new Label();
                lbl.Text = opt.Label;
                lbl.Font = rowFont;
                lbl.ForeColor = TextMain;
                lbl.AutoSize = true;
                lbl.Location = new Point(padX, y + 5);
                Controls.Add(lbl);

                ComboBox cb = new ComboBox();
                cb.DropDownStyle = ComboBoxStyle.DropDownList;
                cb.FlatStyle = FlatStyle.Flat;
                cb.BackColor = BgCard;
                cb.ForeColor = TextMain;
                cb.Font = rowFont;
                cb.Location = new Point(padX + labelW, y);
                cb.Width = comboW;
                cb.Items.AddRange(opt.Names);
                cb.Tag = opt;
                cb.SelectedIndexChanged += OnOptionChanged;
                cb.Enter += delegate(object s, EventArgs e)
                {
                    OptionDef o = (OptionDef)((ComboBox)s).Tag;
                    hintLabel.Text = o.Hint;
                };
                Controls.Add(cb);
                combos[opt.Key] = cb;

                y += 33;
            }

            y += 6;
            Panel hintCard = new Panel();
            hintCard.BackColor = BgCard;
            hintCard.BorderStyle = BorderStyle.FixedSingle;
            hintCard.Location = new Point(padX, y);
            hintCard.Size = new Size(width, 54);

            hintLabel = new Label();
            hintLabel.Font = new Font("Segoe UI", 8.75f);
            hintLabel.ForeColor = TextDim;
            hintLabel.Location = new Point(10, 7);
            hintLabel.Size = new Size(width - 20, 40);
            hintLabel.Text = "Bir ayarın üzerine tıklayarak açıklamasını burada görebilirsiniz. Oyun içindeyken F1 tuşuyla da ayar menüsünü açabilirsiniz.";
            hintCard.Controls.Add(hintLabel);
            Controls.Add(hintCard);

            y += 64;
            statusLabel = new Label();
            statusLabel.Font = new Font("Segoe UI", 9f);
            statusLabel.ForeColor = Accent;
            statusLabel.Location = new Point(padX, y);
            statusLabel.Size = new Size(width, 22);
            Controls.Add(statusLabel);

            y += 26;
            Button playBtn = MakeButton("OYUNU BAŞLAT", true, 210, 42);
            playBtn.Location = new Point(padX, y);
            playBtn.Click += delegate { LaunchGame(); };
            Controls.Add(playBtn);

            Button savesBtn = MakeButton("Kayıt Klasörü", false, 118, 36);
            savesBtn.Location = new Point(padX + 222, y + 3);
            savesBtn.Click += delegate { OpenDir(CurrentDataDir()); };
            Controls.Add(savesBtn);

            Button logsBtn = MakeButton("Loglar", false, 88, 36);
            logsBtn.Location = new Point(padX + 348, y + 3);
            logsBtn.Click += delegate { OpenDir(Path.Combine(Store.HomeDir, "logs")); };
            Controls.Add(logsBtn);

            Button scBtn = MakeButton("Masaüstü Kısayolu", false, 142, 36);
            scBtn.Location = new Point(padX + 444, y + 3);
            scBtn.Click += delegate
            {
                statusLabel.Text = CreateDesktopShortcut()
                    ? "Masaüstüne 'PMex' kısayolu oluşturuldu."
                    : "Kısayol oluşturulamadı.";
            };
            Controls.Add(scBtn);

            Button quitBtn = MakeButton("Kapat", false, 66, 36);
            quitBtn.Location = new Point(padX + 594, y + 3);
            quitBtn.Click += delegate { Close(); };
            Controls.Add(quitBtn);

            ClientSize = new Size(width + padX * 2, y + 60);
            AcceptButton = playBtn;

            LoadSelections();

            if (autoPlay)
            {
                Shown += delegate { LaunchGame(); };
            }
        }

        static Button MakeButton(string text, bool primary, int w, int h)
        {
            Button b = new Button();
            b.Text = text;
            b.Size = new Size(w, h);
            b.FlatStyle = FlatStyle.Flat;
            b.FlatAppearance.BorderColor = primary ? Accent : BorderCol;
            b.BackColor = primary ? Accent : BgCard;
            b.ForeColor = primary ? Color.FromArgb(18, 20, 24) : TextMain;
            b.Font = primary ? new Font("Segoe UI Semibold", 10.5f) : new Font("Segoe UI", 9f);
            b.Cursor = Cursors.Hand;
            return b;
        }

        static OptionDef[] BuildOptions()
        {
            return new OptionDef[]
            {
                new OptionDef(
                    "resolution", "Çözünürlük ve Konsol Profili", "1440",
                    new string[] { "1440", "1080to1440", "4k", "series-s" },
                    new string[] {
                        "2560x1440 — Series X Profili (Önerilen, Native 1440p)",
                        "1920x1080 -> 1440p — Series X Profili (Daha Yüksek FPS)",
                        "3840x2160 (4K) — Series X Profili",
                        "1920x1080 — Series S Profili (En Düşük VRAM Tüketimi)"
                    },
                    "Oyunun çalışacağı konsol profili ve çıktı çözünürlüğü. RTX 4070 SUPER için en ideal görsel/performans dengesi 2560x1440 Series X profilidir."
                ),
                new OptionDef(
                    "dlss", "DLSS Süper Çözünürlük", "quality",
                    new string[] { "quality", "balanced", "performance", "dlaa", "off" },
                    new string[] {
                        "Kalite — Quality (%67 İç Çözünürlük, Önerilen)",
                        "Dengeli — Balanced (%58 İç Çözünürlük)",
                        "Performans — Performance (%50 İç Çözünürlük)",
                        "DLAA (%100 Tam Çözünürlük Keskinleştirme)",
                        "Kapalı (Oyunun Kendi FidelityFX Ölçeklemesi)"
                    },
                    "Oyunun dahili ölçekleyicisi yerine NVIDIA DLSS kullanır. Kare Üretimi (Frame Generation) için DLSS açık olmalıdır."
                ),
                new OptionDef(
                    "framegen", "Kare Üretimi (Frame Gen)", "dlss2x",
                    new string[] { "dlss2x", "fsr2x", "off" },
                    new string[] {
                        "Açık — 2x NVIDIA DLSS Frame Generation (Önerilen)",
                        "Açık — 2x AMD FSR 3 Frame Generation",
                        "Kapalı"
                    },
                    "Render edilen her karenin arasına yapay zekâ ile ek kare üretip akıcılığı ikiye katlar. Tam ekran modunda en kararlı performansı verir."
                ),
                new OptionDef(
                    "display", "Ekran Modu", "fullscreen",
                    new string[] { "fullscreen", "windowed" },
                    new string[] {
                        "Tam Ekran (Çerçevesiz — FrameGen İçin Önerilen)",
                        "Pencereli (Pencere Başlığında Ayrıntılı Sayaç Yazar)"
                    },
                    "Dikkat: Pencereli modda Windows masaüstü birleştiricisi (DWM) DLSS Frame Generation'ı zaman zaman devre dışı bırakabilir. Tam ekran önerilir."
                ),
                new OptionDef(
                    "fps", "Hedef Kare Hızı (FPS)", "60",
                    new string[] { "30", "40", "60", "1000" },
                    new string[] {
                        "30 FPS (Oyunun Orijinal Simülasyon Hızı — En Kararlı Işık)",
                        "40 FPS (Akıcı Simülasyon + 80 FPS'e Kadar FrameGen)",
                        "60 FPS (Önerilen — Yüksek Akıcılık ve Dengeli Zamanlama)",
                        "Sınırsız (1000 FPS — Kilitsiz)"
                    },
                    "Oyunun hedeflediği kare hızı. 30 veya 60 FPS seçildiğinde zamansal ışık/gölge propları çok daha temiz çalışır, üstüne 2x FrameGen eklenir."
                ),
                new OptionDef(
                    "fps_line", "Sol Üst FPS Göstergesi", "1",
                    new string[] { "1", "0" },
                    new string[] {
                        "Açık (Sol Üst Köşede Canlı FPS Satırı)",
                        "Kapalı"
                    },
                    "Tam ekranda sol üst köşede canlı kare hızını (FrameGen dahil) gösterir. Oyun içinde F1 menüsünden de anlık açıp kapatabilirsiniz."
                ),
                new OptionDef(
                    "textures", "Doku ve Renk Kalitesi", "sharp",
                    new string[] { "sharp", "ondemand" },
                    new string[] {
                        "Maksimum Keskinlik — Foxhound THIN_BAKE=2 + RAM Koruması (Önerilen)",
                        "İhtiyaca Göre Yükle (Daha Az VRAM Kullanır)"
                    },
                    "Foxhound 0.2.0-pre.5 yaması: kıyafet/cilt renk fırınlamasını düzeltir ve 12 GB VRAM dolsa bile dokuları bulanıklaştırmadan tam keskinlikte tutar."
                ),
                new OptionDef(
                    "rtgi", "PMex RTGI (Işın İzlemeli GI)", "1",
                    new string[] { "2", "1", "0" },
                    new string[] {
                        "Ultra — 12 Yönlü Derin Işın Yürütme + Güçlü Renk Sıçraması",
                        "Yüksek — 6 Yönlü GTAO + Işın Yürütmeli Dolaylı Işık (Önerilen)",
                        "Kapalı — Standart Küresel Aydınlatma Tahmini"
                    },
                    "Yerel D3D12 SSRTGI: ekran-uzayı ışın yürütme (HBIL + GTAO), yüzeylerden renk sıçraması (color bleeding) ve yansıma ışınları. Oyun içinde F1 menüsünden anlık (LIVE) değiştirilebilir!"
                ),
                new OptionDef(
                    "ambient", "Karanlık Alan Aydınlatması", "0.8",
                    new string[] { "0.6", "0.8", "1.0", "1.3", "1.6" },
                    new string[] {
                        "Daha Koyu Gölgeler (0.6)",
                        "Doğal Referans Aydınlatma (0.8 — Önerilen)",
                        "Biraz Daha Aydınlık İç Mekânlar (1.0)",
                        "Aydınlık (1.3)",
                        "En Parlak (1.6)"
                    },
                    "Işın izleme (Ray Tracing) kapalıyken iç mekân ve gölgelerdeki dolaylı ışık şiddetini belirler."
                ),
                new OptionDef(
                    "vram", "VRAM Bellek Limiti", "auto",
                    new string[] { "auto", "8", "10", "12", "16" },
                    new string[] {
                        "Otomatik (Windows'un Bildirdiği Ekran Kartı Belleği)",
                        "8 GB Sınırı",
                        "10 GB Sınırı",
                        "12 GB Sınırı",
                        "16 GB Sınırı"
                    },
                    "Arka planda başka ağır uygulamalar açıksa VRAM sınırını düşürebilirsiniz; normal kullanımda Otomatik önerilir."
                ),
                new OptionDef(
                    "turkish", "Türkçe Dil Paketi", "1",
                    new string[] { "1", "0" },
                    new string[] {
                        "Açık — Tam Türkçe (447.513 Çevrilmiş Metin, Ayarlar -> Dil -> Türkçe)",
                        "Kapalı — Orijinal İngilizce"
                    },
                    "Orijinal .rpf dosyalarına dokunmadan DirectStorage üzerinden canlı Tam Türkçe dil paketini yükler."
                ),
                new OptionDef(
                    "profile", "Oyun Kayıt Profili (Save)", "1",
                    new string[] { "1", "2", "3", "4" },
                    new string[] {
                        "Profil 1 — Ana Kayıtlarım (Otomatik Yedekli)",
                        "Profil 2 — Bağımsız Test Kaydı 2",
                        "Profil 3 — Bağımsız Kayıt 3",
                        "Profil 4 — Bağımsız Kayıt 4"
                    },
                    "Profil 1 mevcut ana oyun kaydınızı kullanır. Diğer profiller birbirinden tamamen bağımsız ayrı kayıt klasörleri açar."
                ),
                new OptionDef(
                    "priority", "İşlemci (CPU) Önceliği", "above",
                    new string[] { "above", "high", "normal" },
                    new string[] {
                        "Normalin Üstü (Önerilen)",
                        "Yüksek (High)",
                        "Normal"
                    },
                    "Arka plan işlemlerinin kare hazırlama süresini etkilememesi için PMex işlem önceliğini belirler."
                )
            };
        }

        void LoadSelections()
        {
            suppressEvents = true;
            foreach (OptionDef opt in options)
            {
                ComboBox cb = combos[opt.Key];
                string saved = store.Get(opt.Key, opt.DefaultVal);
                int idx = Array.IndexOf(opt.Values, saved);
                cb.SelectedIndex = idx >= 0 ? idx : Array.IndexOf(opt.Values, opt.DefaultVal);
            }
            UpdateDependentStates();
            suppressEvents = false;
        }

        void UpdateDependentStates()
        {
            bool dlssOn = SelectedVal("dlss") != "off";
            combos["framegen"].Enabled = dlssOn;
        }

        string SelectedVal(string key)
        {
            OptionDef opt = (OptionDef)combos[key].Tag;
            int idx = combos[key].SelectedIndex;
            return idx >= 0 ? opt.Values[idx] : opt.DefaultVal;
        }

        void OnOptionChanged(object sender, EventArgs e)
        {
            if (suppressEvents) return;
            ComboBox cb = (ComboBox)sender;
            OptionDef opt = (OptionDef)cb.Tag;
            if (cb.SelectedIndex >= 0)
            {
                store.Set(opt.Key, opt.Values[cb.SelectedIndex]);
                store.Save();
            }
            UpdateDependentStates();
            hintLabel.Text = opt.Hint;
        }

        string CurrentDataDir()
        {
            string prof = SelectedVal("profile");
            string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (prof == "1")
                return Path.Combine(local, "victory", "data");
            return Path.Combine(Store.HomeDir, "data-profile" + prof);
        }

        static void OpenDir(string path)
        {
            try
            {
                Directory.CreateDirectory(path);
                Process.Start("explorer.exe", "\"" + path + "\"");
            }
            catch { }
        }

        bool CreateDesktopShortcut()
        {
            try
            {
                string lnkPath = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                    "PMex.lnk"
                );
                IShellLinkW link = (IShellLinkW)new ShellLinkObject();
                link.SetPath(Application.ExecutablePath);
                link.SetWorkingDirectory(binDir);
                link.SetDescription("PMex Başlatıcı");
                ((System.Runtime.InteropServices.ComTypes.IPersistFile)link).Save(lnkPath, false);
                return true;
            }
            catch
            {
                return false;
            }
        }

        void BackupSaves(string dataDir, string profile)
        {
            try
            {
                string src = Path.Combine(dataDir, "7952987A");
                if (!Directory.Exists(src)) return;
                string backupRoot = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
                    "pmex-save-backups"
                );
                string dest = Path.Combine(
                    backupRoot,
                    "P" + profile + "-7952987A-" + DateTime.Now.ToString("yyyyMMdd-HHmmss")
                );
                CopyDirectory(src, dest);
            }
            catch { }
        }

        static void CopyDirectory(string sourceDir, string destDir)
        {
            Directory.CreateDirectory(destDir);
            foreach (string file in Directory.GetFiles(sourceDir))
            {
                File.Copy(file, Path.Combine(destDir, Path.GetFileName(file)), true);
            }
            foreach (string sub in Directory.GetDirectories(sourceDir))
            {
                CopyDirectory(sub, Path.Combine(destDir, Path.GetFileName(sub)));
            }
        }

        void DisableDriverSmoothMotion()
        {
            try
            {
                string sm = Path.Combine(rootDir, "smooth-motion.ps1");
                if (!File.Exists(sm)) return;
                ProcessStartInfo psi = new ProcessStartInfo(
                    "powershell.exe",
                    "-NoProfile -ExecutionPolicy Bypass -File \"" + sm + "\" -Action Off"
                );
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                using (Process p = Process.Start(psi))
                {
                    if (p != null) p.WaitForExit(3000);
                }
            }
            catch { }
        }

        void LaunchGame()
        {
            foreach (string procName in new string[] { "PMex", "victory" })
            {
                if (Process.GetProcessesByName(procName).Length > 0)
                {
                    MessageBox.Show(
                        this,
                        "Oyun şu anda zaten çalışıyor (" + procName + ".exe).\nYeni ayarlarla başlatmak için önce açık olan oyun penceresini kapatın.",
                        "PMex",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Warning
                    );
                    return;
                }
            }

            string pmexExe = Path.Combine(binDir, "PMex.exe");
            string gameDir = Path.Combine(rootDir, "game");
            string gameExe = Path.Combine(gameDir, "game_scarlett_master.exe");
            string configToml = Path.Combine(pmexRepo, "victory.toml");
            string streamlineDir = Path.Combine(pmexRepo, "nvidia-sdk", "Streamline", "bin", "x64");
            string cacheDir = Path.Combine(Store.HomeDir, "cache");

            if (!File.Exists(pmexExe))
            {
                MessageBox.Show(this, "PMex.exe bulunamadı:\n" + pmexExe, "PMex", MessageBoxButtons.OK, MessageBoxIcon.Error);
                return;
            }
            if (!File.Exists(gameExe))
            {
                MessageBox.Show(this, "Oyun dosyası bulunamadı:\n" + gameExe, "PMex", MessageBoxButtons.OK, MessageBoxIcon.Error);
                return;
            }

            store.Save();

            string resChoice = SelectedVal("resolution");
            bool seriesS = resChoice == "series-s";
            string resArg = seriesS ? "1440" : resChoice;
            string dlss = SelectedVal("dlss");
            string fg = dlss == "off" ? "off" : SelectedVal("framegen");
            string display = SelectedVal("display");
            string fps = SelectedVal("fps");
            string fpsLine = SelectedVal("fps_line");
            string textures = SelectedVal("textures");
            string rtgi = SelectedVal("rtgi");
            string ambient = SelectedVal("ambient");
            string vram = SelectedVal("vram");
            string turkish = SelectedVal("turkish");
            string profile = SelectedVal("profile");
            string priority = SelectedVal("priority");

            string dataDir = CurrentDataDir();
            Directory.CreateDirectory(Store.HomeDir);
            Directory.CreateDirectory(cacheDir);
            Directory.CreateDirectory(dataDir);

            statusLabel.Text = "Kayıt yedekleniyor ve PMex hazırlanıyor...";
            Application.DoEvents();

            BackupSaves(dataDir, profile);
            DisableDriverSmoothMotion();

            string fgMenuVal = fg == "off" ? "0" : "2";
            string fgTypeVal = fg == "fsr2x" ? "fsr" : "dlss";

            // Sync F1 menu settings file so F1 menu matches launcher choices 100%
            string settingsFile = Path.Combine(Store.HomeDir, "victory-settings.txt");
            List<string> menuLines = new List<string>();
            menuLines.Add("# Saved by PMex Launcher; synced with F1 PMEX SETTINGS.");
            menuLines.Add("VICTORY_MENU_CONSOLE=" + (seriesS ? "series-s" : "series-x"));
            menuLines.Add("VICTORY_MENU_RES=" + resArg);
            menuLines.Add("VICTORY_MENU_DLSS=" + dlss);
            menuLines.Add("VICTORY_MENU_FRAMEGEN=" + fgMenuVal);
            menuLines.Add("VICTORY_MENU_FG_TYPE=" + fgTypeVal);
            menuLines.Add("VICTORY_MENU_FPS=" + fps);
            menuLines.Add("VICTORY_FULLSCREEN=" + (display == "fullscreen" ? "1" : ""));
            menuLines.Add("VICTORY_FPS_LINE=" + fpsLine);
            menuLines.Add("VICTORY_RTGI=" + rtgi);
            menuLines.Add("VICTORY_AMBIENT=" + ambient);
            menuLines.Add("VICTORY_MOUSE_LOOK=1");
            menuLines.Add("VICTORY_MOUSE_SENS=1.0");
            menuLines.Add("VICTORY_PLACED_ORDER=1");
            menuLines.Add("VICTORY_WIDE_THREADS=6");
            menuLines.Add("VICTORY_THIN_BAKE=2");
            menuLines.Add("VICTORY_TEXTURES_IN_PC=1");
            menuLines.Add("VICTORY_FIRST_HOLD=1");
            menuLines.Add("VICTORY_FAULT_UNLOCKED=1");
            menuLines.Add("VICTORY_LEVELS_ON_DEMAND=" + (textures == "ondemand" ? "1" : "0"));
            menuLines.Add("VICTORY_THIN_THREADS=12");
            menuLines.Add("VICTORY_UNDER_THREADS=8");
            menuLines.Add("VICTORY_LAND_THREADS=6");
            if (vram != "auto")
            {
                int vramMb = int.Parse(vram) * 1024;
                menuLines.Add("VICTORY_VRAM_BUDGET_MB=" + vramMb);
            }
            File.WriteAllLines(settingsFile, menuLines.ToArray(), new UTF8Encoding(false));

            List<string> args = new List<string>();
            args.Add("play");
            args.Add("\"" + gameExe + "\"");
            if (seriesS) args.Add("--series-s");
            else { args.Add("--res"); args.Add(resArg); }
            args.Add("--dlss"); args.Add(dlss);
            args.Add("--fg-type"); args.Add(fgTypeVal);
            if (fg != "off") { args.Add("--framegen"); args.Add("2"); }
            args.Add("--fps"); args.Add(fps);

            args.Add("--set"); args.Add("VICTORY_FPS_LINE=" + fpsLine);
            args.Add("--set"); args.Add("VICTORY_RTGI=" + rtgi);
            args.Add("--set"); args.Add("VICTORY_AMBIENT=" + ambient);
            args.Add("--set"); args.Add("VICTORY_MOUSE_LOOK=1");
            args.Add("--set"); args.Add("VICTORY_MOUSE_SENS=1.0");
            args.Add("--set"); args.Add("VICTORY_PLACED_ORDER=1");
            args.Add("--set"); args.Add("VICTORY_WIDE_THREADS=6");
            args.Add("--set"); args.Add("VICTORY_THIN_BAKE=2");
            args.Add("--set"); args.Add("VICTORY_TEXTURES_IN_PC=1");
            args.Add("--set"); args.Add("VICTORY_FIRST_HOLD=1");
            args.Add("--set"); args.Add("VICTORY_FAULT_UNLOCKED=1");
            args.Add("--set"); args.Add("VICTORY_LEVELS_ON_DEMAND=" + (textures == "ondemand" ? "1" : "0"));
            args.Add("--set"); args.Add("VICTORY_THIN_THREADS=12");
            args.Add("--set"); args.Add("VICTORY_UNDER_THREADS=8");
            args.Add("--set"); args.Add("VICTORY_LAND_THREADS=6");
            args.Add("--set"); args.Add("VICTORY_TURKISH=" + turkish);
            if (display == "fullscreen")
            {
                args.Add("--set"); args.Add("VICTORY_FULLSCREEN=1");
            }
            if (vram != "auto")
            {
                int vramMb = int.Parse(vram) * 1024;
                args.Add("--set"); args.Add("VICTORY_VRAM_BUDGET_MB=" + vramMb);
            }
            if (profile != "1")
            {
                args.Add("--set"); args.Add("\"VICTORY_GAMERTAG=Player " + profile + "\"");
            }

            ProcessStartInfo psi = new ProcessStartInfo(pmexExe, string.Join(" ", args.ToArray()));
            psi.WorkingDirectory = pmexRepo;
            psi.UseShellExecute = false;
            psi.EnvironmentVariables["VICTORY_HOME"] = Store.HomeDir;
            psi.EnvironmentVariables["VICTORY_CONFIG"] = configToml;
            psi.EnvironmentVariables["VICTORY_GAME_DIR"] = gameDir;
            psi.EnvironmentVariables["VICTORY_CACHE_DIR"] = cacheDir;
            psi.EnvironmentVariables["VICTORY_DATA_DIR"] = dataDir;
            psi.EnvironmentVariables["VICTORY_STREAMLINE_DIR"] = streamlineDir;
            psi.EnvironmentVariables["VICTORY_TURKISH"] = turkish;

            try
            {
                Process p = Process.Start(psi);
                if (p != null)
                {
                    try
                    {
                        p.PriorityClass = priority == "high"
                            ? ProcessPriorityClass.High
                            : priority == "above"
                                ? ProcessPriorityClass.AboveNormal
                                : ProcessPriorityClass.Normal;
                    }
                    catch { }
                }
                Close();
            }
            catch (Exception ex)
            {
                MessageBox.Show(this, "Oyun başlatılamadı:\n" + ex.Message, "PMex", MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
        }
    }

    static class Program
    {
        [STAThread]
        static void Main(string[] args)
        {
            Native.SetProcessDPIAware();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            bool autoPlay = false;
            foreach (string a in args)
            {
                if (a == "--play" || a == "-play") autoPlay = true;
            }
            Application.Run(new MainForm(autoPlay));
        }
    }
}
