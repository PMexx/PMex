using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

[assembly: AssemblyTitle("PMex Launcher")]
[assembly: AssemblyProduct("PMex")]
[assembly: AssemblyDescription("PMex Portable Graphics, Performance, Profile & Language Launcher")]
[assembly: AssemblyVersion("1.0.1.0")]
[assembly: AssemblyFileVersion("1.0.1.0")]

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
        public string LabelTr;
        public string LabelEn;
        public string DefaultVal;
        public string[] Values;
        public string[] NamesTr;
        public string[] NamesEn;
        public string HintTr;
        public string HintEn;
        public bool Advanced;

        public OptionDef(
            string key,
            string labelTr,
            string labelEn,
            string defVal,
            string[] values,
            string[] namesTr,
            string[] namesEn,
            string hintTr,
            string hintEn,
            bool advanced
        )
        {
            Key = key;
            LabelTr = labelTr;
            LabelEn = labelEn;
            DefaultVal = defVal;
            Values = values;
            NamesTr = namesTr;
            NamesEn = namesEn;
            HintTr = hintTr;
            HintEn = hintEn;
            Advanced = advanced;
        }

        public string GetLabel(bool isTr)
        {
            return isTr ? LabelTr : LabelEn;
        }

        public string[] GetNames(bool isTr)
        {
            return isTr ? NamesTr : NamesEn;
        }

        public string GetHint(bool isTr)
        {
            return isTr ? HintTr : HintEn;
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
            int schema = 0;
            string schemaRaw;
            if (s.map.TryGetValue("schema", out schemaRaw)) int.TryParse(schemaRaw, out schema);
            if (schema < 18)
            {
                string tex;
                if (s.map.TryGetValue("textures", out tex) && string.Equals(tex, "sharp", StringComparison.OrdinalIgnoreCase))
                {
                    s.map["textures"] = "ondemand";
                }
                s.map["schema"] = "18";
                s.Save();
            }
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
        static readonly Color BgTabIdle = Color.FromArgb(25, 28, 35);
        static readonly Color TextMain = Color.FromArgb(236, 239, 244);
        static readonly Color TextDim = Color.FromArgb(156, 164, 178);
        static readonly Color Accent = Color.FromArgb(240, 148, 46);
        static readonly Color BorderCol = Color.FromArgb(58, 64, 78);
        static readonly Color OkCol = Color.FromArgb(95, 200, 120);
        static readonly Color WarnCol = Color.FromArgb(235, 175, 75);
        static readonly Color ErrCol = Color.FromArgb(225, 95, 95);

        readonly Store store = Store.Load();
        readonly string exeDir;
        readonly string baseDir;
        readonly string parentOfBase;
        readonly string localAppData;
        readonly OptionDef[] options;

        readonly Dictionary<string, Label> rowLabels = new Dictionary<string, Label>();
        readonly Dictionary<string, ComboBox> combos = new Dictionary<string, ComboBox>();

        readonly Label badgeLabel;
        readonly Button langBtn;

        readonly Label gameLbl;
        readonly TextBox gamePathBox;
        readonly Button browseBtn;
        readonly Label statusPmexLbl;
        readonly Label statusDlssLbl;
        readonly Label statusFsrLbl;
        readonly Label statusTrLbl;
        readonly Button getDlssBtn;
        readonly Button getFsrBtn;

        readonly Button tabGenBtn;
        readonly Button tabAdvBtn;
        readonly Panel tabGenBar;
        readonly Panel tabAdvBar;
        readonly Panel generalPanel;
        readonly Panel advancedPanel;

        readonly Label hintLabel;
        readonly Label statusLabel;

        readonly Button playBtn;
        readonly Button preloadBtn;
        readonly Button savesBtn;
        readonly Button logsBtn;
        readonly Button scBtn;
        readonly Button quitBtn;

        bool isTr;
        bool advSelected;
        bool suppressEvents;
        bool sdkBusy;
        string customStatusText;
        OptionDef lastFocusedOpt;

        public MainForm(bool autoPlay)
        {
            string rawExeDir = Path.GetDirectoryName(Application.ExecutablePath);
            if (string.IsNullOrEmpty(rawExeDir))
                rawExeDir = AppDomain.CurrentDomain.BaseDirectory;
            exeDir = rawExeDir.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);

            DirectoryInfo exeParent = Directory.GetParent(exeDir);
            if (string.Equals(Path.GetFileName(exeDir), "bin", StringComparison.OrdinalIgnoreCase) && exeParent != null)
                baseDir = exeParent.FullName;
            else
                baseDir = exeDir;

            DirectoryInfo baseParent = Directory.GetParent(baseDir);
            parentOfBase = baseParent != null ? baseParent.FullName : null;
            localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);

            string savedLang = store.Get("lang", "");
            if (string.IsNullOrEmpty(savedLang))
            {
                isTr = CultureInfo.CurrentUICulture.TwoLetterISOLanguageName.Equals("tr", StringComparison.OrdinalIgnoreCase);
            }
            else
            {
                isTr = string.Equals(savedLang, "tr", StringComparison.OrdinalIgnoreCase);
            }

            options = BuildOptions();

            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = BgDark;
            ForeColor = TextMain;
            AutoScaleDimensions = new SizeF(96f, 96f);
            AutoScaleMode = AutoScaleMode.Dpi;

            int padX = 20;
            int width = 660;

            // Header (y = 14..52)
            Label title = new Label();
            title.Text = "PMex";
            title.Font = new Font("Segoe UI Semibold", 19f);
            title.ForeColor = Accent;
            title.AutoSize = true;
            title.Location = new Point(padX, 12);
            Controls.Add(title);

            badgeLabel = new Label();
            badgeLabel.Font = new Font("Segoe UI", 9.25f);
            badgeLabel.ForeColor = TextDim;
            badgeLabel.AutoSize = true;
            badgeLabel.Location = new Point(padX + 86, 22);
            Controls.Add(badgeLabel);

            langBtn = MakeButton("EN", false, 52, 26);
            langBtn.Font = new Font("Segoe UI Semibold", 8.5f);
            langBtn.Location = new Point(padX + width - 52, 16);
            langBtn.Click += delegate
            {
                isTr = !isTr;
                store.Set("lang", isTr ? "tr" : "en");
                store.Save();
                customStatusText = null;
                ApplyLanguage();
            };
            Controls.Add(langBtn);

            // Setup & SDK Card (y = 56..144)
            Panel setupCard = new Panel();
            setupCard.BackColor = BgCard;
            setupCard.BorderStyle = BorderStyle.FixedSingle;
            setupCard.Location = new Point(padX, 56);
            setupCard.Size = new Size(width, 86);
            Controls.Add(setupCard);

            gameLbl = new Label();
            gameLbl.Font = new Font("Segoe UI", 8.75f);
            gameLbl.ForeColor = TextMain;
            gameLbl.AutoSize = false;
            gameLbl.Location = new Point(10, 12);
            gameLbl.Size = new Size(122, 20);
            setupCard.Controls.Add(gameLbl);

            gamePathBox = new TextBox();
            gamePathBox.ReadOnly = true;
            gamePathBox.BackColor = BgDark;
            gamePathBox.ForeColor = TextMain;
            gamePathBox.BorderStyle = BorderStyle.FixedSingle;
            gamePathBox.Font = new Font("Segoe UI", 8.75f);
            gamePathBox.Location = new Point(136, 9);
            gamePathBox.Size = new Size(418, 23);
            setupCard.Controls.Add(gamePathBox);

            browseBtn = MakeButton("Browse...", false, 90, 24);
            browseBtn.Font = new Font("Segoe UI", 8.5f);
            browseBtn.Location = new Point(560, 8);
            browseBtn.Click += delegate { BrowseGameExe(); };
            setupCard.Controls.Add(browseBtn);

            Font stFont = new Font("Segoe UI Semibold", 8.5f);
            statusPmexLbl = new Label();
            statusPmexLbl.Font = stFont;
            statusPmexLbl.AutoSize = false;
            statusPmexLbl.Location = new Point(10, 48);
            statusPmexLbl.Size = new Size(118, 20);
            setupCard.Controls.Add(statusPmexLbl);

            statusDlssLbl = new Label();
            statusDlssLbl.Font = stFont;
            statusDlssLbl.AutoSize = false;
            statusDlssLbl.Location = new Point(132, 48);
            statusDlssLbl.Size = new Size(106, 20);
            setupCard.Controls.Add(statusDlssLbl);

            statusFsrLbl = new Label();
            statusFsrLbl.Font = stFont;
            statusFsrLbl.AutoSize = false;
            statusFsrLbl.Location = new Point(242, 48);
            statusFsrLbl.Size = new Size(106, 20);
            setupCard.Controls.Add(statusFsrLbl);

            statusTrLbl = new Label();
            statusTrLbl.Font = stFont;
            statusTrLbl.AutoSize = false;
            statusTrLbl.Location = new Point(352, 48);
            statusTrLbl.Size = new Size(92, 20);
            setupCard.Controls.Add(statusTrLbl);

            getDlssBtn = MakeButton("Get DLSS", false, 98, 26);
            getDlssBtn.Font = new Font("Segoe UI", 8.25f);
            getDlssBtn.Location = new Point(448, 44);
            getDlssBtn.Click += delegate { DownloadSdkAsync("dlss"); };
            setupCard.Controls.Add(getDlssBtn);

            getFsrBtn = MakeButton("Get FSR 3", false, 98, 26);
            getFsrBtn.Font = new Font("Segoe UI", 8.25f);
            getFsrBtn.Location = new Point(552, 44);
            getFsrBtn.Click += delegate { DownloadSdkAsync("fsr"); };
            setupCard.Controls.Add(getFsrBtn);

            // Tab Strip (y = 152..184)
            tabGenBtn = MakeTabButton(padX, 152, 160);
            tabGenBtn.Click += delegate { SwitchTab(false); };
            Controls.Add(tabGenBtn);

            tabGenBar = new Panel();
            tabGenBar.Location = new Point(padX, 181);
            tabGenBar.Size = new Size(160, 2);
            Controls.Add(tabGenBar);

            tabAdvBtn = MakeTabButton(padX + 166, 152, 180);
            tabAdvBtn.Click += delegate { SwitchTab(true); };
            Controls.Add(tabAdvBtn);

            tabAdvBar = new Panel();
            tabAdvBar.Location = new Point(padX + 166, 181);
            tabAdvBar.Size = new Size(180, 2);
            Controls.Add(tabAdvBar);

            Panel tabSep = new Panel();
            tabSep.BackColor = BorderCol;
            tabSep.Location = new Point(padX, 183);
            tabSep.Size = new Size(width, 1);
            Controls.Add(tabSep);

            // Option Panels (y = 190..484)
            generalPanel = new Panel();
            generalPanel.BackColor = BgDark;
            generalPanel.Location = new Point(padX, 190);
            generalPanel.Size = new Size(width, 294);
            Controls.Add(generalPanel);

            advancedPanel = new Panel();
            advancedPanel.BackColor = BgDark;
            advancedPanel.Location = new Point(padX, 190);
            advancedPanel.Size = new Size(width, 294);
            advancedPanel.Visible = false;
            Controls.Add(advancedPanel);

            Font rowFont = new Font("Segoe UI", 9.25f);
            int labelW = 210;
            int comboW = width - labelW;
            int yGen = 2;
            int yAdv = 2;

            foreach (OptionDef opt in options)
            {
                Panel host = opt.Advanced ? advancedPanel : generalPanel;
                int rowY = opt.Advanced ? yAdv : yGen;
                int step = opt.Advanced ? 29 : 31;

                Label lbl = new Label();
                lbl.Font = rowFont;
                lbl.ForeColor = TextMain;
                lbl.AutoSize = false;
                lbl.Location = new Point(0, rowY + 4);
                lbl.Size = new Size(labelW - 8, 22);
                host.Controls.Add(lbl);
                rowLabels[opt.Key] = lbl;

                ComboBox cb = new ComboBox();
                cb.DropDownStyle = ComboBoxStyle.DropDownList;
                cb.FlatStyle = FlatStyle.Flat;
                cb.BackColor = BgCard;
                cb.ForeColor = TextMain;
                cb.Font = rowFont;
                cb.Location = new Point(labelW, rowY);
                cb.Width = comboW;
                cb.Tag = opt;
                cb.SelectedIndexChanged += OnOptionChanged;
                cb.Enter += delegate(object s, EventArgs e)
                {
                    OptionDef o = (OptionDef)((ComboBox)s).Tag;
                    lastFocusedOpt = o;
                    hintLabel.Text = o.GetHint(isTr);
                };
                host.Controls.Add(cb);
                combos[opt.Key] = cb;

                if (opt.Advanced) yAdv += step;
                else yGen += step;
            }

            // Hint Card (y = 490..538)
            Panel hintCard = new Panel();
            hintCard.BackColor = BgCard;
            hintCard.BorderStyle = BorderStyle.FixedSingle;
            hintCard.Location = new Point(padX, 490);
            hintCard.Size = new Size(width, 48);
            Controls.Add(hintCard);

            hintLabel = new Label();
            hintLabel.Font = new Font("Segoe UI", 8.5f);
            hintLabel.ForeColor = TextDim;
            hintLabel.Location = new Point(10, 5);
            hintLabel.Size = new Size(width - 20, 38);
            hintCard.Controls.Add(hintLabel);

            // Status Bar (y = 544..564)
            statusLabel = new Label();
            statusLabel.Font = new Font("Segoe UI", 8.75f);
            statusLabel.ForeColor = Accent;
            statusLabel.Location = new Point(padX, 544);
            statusLabel.Size = new Size(width, 20);
            Controls.Add(statusLabel);

            // Action Bar (y = 570..612)
            playBtn = MakeButton("LAUNCH GAME", true, 160, 40);
            playBtn.Location = new Point(padX, 570);
            playBtn.Click += delegate { LaunchGame(); };
            Controls.Add(playBtn);

            preloadBtn = MakeButton("Preload Shaders", false, 148, 36);
            preloadBtn.FlatAppearance.BorderColor = Accent;
            preloadBtn.Location = new Point(padX + 168, 572);
            preloadBtn.Click += delegate { PreloadShadersAsync(); };
            preloadBtn.Enter += delegate
            {
                hintLabel.Text = T(
                    "Tüm shader ve pipeline'ları oyuna girmeden önce önbelleğe (cache) hazırlar; ilk çalıştırmadaki takılmaları ciddi şekilde azaltır.",
                    "Pre-translates all shaders and builds cached pipelines before launch, significantly reducing first-run stuttering."
                );
            };
            Controls.Add(preloadBtn);

            savesBtn = MakeButton("Saves", false, 82, 36);
            savesBtn.Location = new Point(padX + 324, 572);
            savesBtn.Click += delegate { OpenDir(CurrentDataDir()); };
            Controls.Add(savesBtn);

            logsBtn = MakeButton("Logs", false, 66, 36);
            logsBtn.Location = new Point(padX + 412, 572);
            logsBtn.Click += delegate { OpenDir(Path.Combine(Store.HomeDir, "logs")); };
            Controls.Add(logsBtn);

            scBtn = MakeButton("Shortcut", false, 98, 36);
            scBtn.Location = new Point(padX + 484, 572);
            scBtn.Click += delegate
            {
                customStatusText = CreateDesktopShortcut()
                    ? T("Masaüstüne 'PMex' kısayolu oluşturuldu.", "Desktop shortcut 'PMex' created.")
                    : T("Kısayol oluşturulamadı.", "Could not create desktop shortcut.");
                UpdateStatusLine();
            };
            Controls.Add(scBtn);

            quitBtn = MakeButton("Close", false, 72, 36);
            quitBtn.Location = new Point(padX + 588, 572);
            quitBtn.Click += delegate { Close(); };
            Controls.Add(quitBtn);

            ClientSize = new Size(width + padX * 2, 626);
            AcceptButton = playBtn;

            ApplyLanguage();
            SwitchTab(false);

            if (autoPlay)
            {
                Shown += delegate { LaunchGame(); };
            }
        }

        string T(string trText, string enText)
        {
            return isTr ? trText : enText;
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
            b.Font = primary ? new Font("Segoe UI Semibold", 10f) : new Font("Segoe UI", 8.75f);
            b.Cursor = Cursors.Hand;
            return b;
        }

        static Button MakeTabButton(int x, int y, int w)
        {
            Button b = new Button();
            b.Location = new Point(x, y);
            b.Size = new Size(w, 28);
            b.FlatStyle = FlatStyle.Flat;
            b.FlatAppearance.BorderSize = 0;
            b.Font = new Font("Segoe UI Semibold", 9.25f);
            b.Cursor = Cursors.Hand;
            return b;
        }

        void SwitchTab(bool advanced)
        {
            advSelected = advanced;
            generalPanel.Visible = !advanced;
            advancedPanel.Visible = advanced;

            tabGenBtn.BackColor = advanced ? BgTabIdle : BgCard;
            tabGenBtn.ForeColor = advanced ? TextDim : TextMain;
            tabGenBar.BackColor = advanced ? BgDark : Accent;

            tabAdvBtn.BackColor = advanced ? BgCard : BgTabIdle;
            tabAdvBtn.ForeColor = advanced ? TextMain : TextDim;
            tabAdvBar.BackColor = advanced ? Accent : BgDark;
        }

        void ApplyLanguage()
        {
            Text = T("PMex Başlatıcı — Taşınabilir Xbox Series X|S Başlatıcısı", "PMex Launcher — Portable Xbox Series X|S Runner");
            badgeLabel.Text = T("SSRTGI  •  DLSS / FSR FrameGen  •  Tam Türkçe  •  Otomatik Donanım Ölçekleme", "SSRTGI  •  DLSS / FSR FrameGen  •  Full Localization  •  Auto Hardware Scaling");
            langBtn.Text = isTr ? "EN" : "TR";

            gameLbl.Text = T("Oyun Dosyası (.exe):", "Game Executable:");
            browseBtn.Text = T("Gözat...", "Browse...");
            getDlssBtn.Text = T("DLSS İndir", "Get DLSS");
            getFsrBtn.Text = T("FSR 3 İndir", "Get FSR 3");

            tabGenBtn.Text = T("Genel Ayarlar", "General");
            tabAdvBtn.Text = T("Gelişmiş / Bellek", "Advanced / Memory");

            playBtn.Text = T("OYUNU BAŞLAT", "LAUNCH GAME");
            preloadBtn.Text = T("Shader/PSO Hazırla", "Preload Shaders");
            savesBtn.Text = T("Kayıtlar", "Saves");
            logsBtn.Text = T("Loglar", "Logs");
            scBtn.Text = T("Kısayol", "Shortcut");
            quitBtn.Text = T("Kapat", "Close");

            suppressEvents = true;
            foreach (OptionDef opt in options)
            {
                rowLabels[opt.Key].Text = opt.GetLabel(isTr);
                ComboBox cb = combos[opt.Key];
                string currentVal = store.Get(opt.Key, opt.DefaultVal);
                cb.Items.Clear();
                cb.Items.AddRange(opt.GetNames(isTr));
                int idx = Array.IndexOf(opt.Values, currentVal);
                cb.SelectedIndex = idx >= 0 ? idx : Array.IndexOf(opt.Values, opt.DefaultVal);
            }
            UpdateDependentStates();
            suppressEvents = false;

            hintLabel.Text = lastFocusedOpt != null
                ? lastFocusedOpt.GetHint(isTr)
                : T(
                    "Bir ayarın üzerine tıklayarak açıklamasını görebilirsiniz. Oyun içinde F1 tuşuyla da ayar menüsünü açabilirsiniz.",
                    "Select any setting to view its description. Press F1 in-game to open the live settings overlay."
                );

            RefreshSetupStatus();
            UpdateStatusLine();
        }

        string FindPmexExe()
        {
            string[] candidates = new string[]
            {
                Path.Combine(exeDir, "PMex.exe"),
                Path.Combine(exeDir, "victory.exe"),
                Path.Combine(baseDir, "bin", "PMex.exe"),
                Path.Combine(baseDir, "bin", "victory.exe")
            };
            foreach (string c in candidates)
            {
                if (File.Exists(c)) return c;
            }
            return null;
        }

        string FindConfigToml()
        {
            string[] candidates = new string[]
            {
                Path.Combine(baseDir, "victory.toml"),
                Path.Combine(exeDir, "victory.toml")
            };
            foreach (string c in candidates)
            {
                if (File.Exists(c)) return c;
            }
            return null;
        }

        static string ReadGameDirFromToml(string tomlPath)
        {
            try
            {
                foreach (string raw in File.ReadAllLines(tomlPath, Encoding.UTF8))
                {
                    string line = raw.Trim();
                    if (line.StartsWith("#")) continue;
                    Match m = Regex.Match(line, "^game_dir\\s*=\\s*['\"]([^'\"]+)['\"]");
                    if (m.Success) return m.Groups[1].Value.Trim();
                }
            }
            catch { }
            return null;
        }

        string FindGameExe()
        {
            string saved = store.Get("game_exe", "");
            if (!string.IsNullOrEmpty(saved) && File.Exists(saved)) return saved;

            string toml = FindConfigToml();
            if (toml != null)
            {
                string gdir = ReadGameDirFromToml(toml);
                if (!string.IsNullOrEmpty(gdir))
                {
                    string cToml = Path.Combine(gdir, "game_scarlett_master.exe");
                    if (File.Exists(cToml)) return cToml;
                }
            }

            string cLocal = Path.Combine(baseDir, "game", "game_scarlett_master.exe");
            if (File.Exists(cLocal)) return cLocal;

            if (parentOfBase != null)
            {
                string cParent = Path.Combine(parentOfBase, "game", "game_scarlett_master.exe");
                if (File.Exists(cParent)) return cParent;
            }
            return null;
        }

        string FindStreamlineDir()
        {
            string[] candidates = new string[]
            {
                Path.Combine(exeDir, "nvidia-sdk", "Streamline", "bin", "x64"),
                Path.Combine(baseDir, "nvidia-sdk", "Streamline", "bin", "x64"),
                Path.Combine(Store.HomeDir, "nvidia-sdk", "Streamline", "bin", "x64"),
                Path.Combine(localAppData, "victory", "nvidia-sdk", "Streamline", "bin", "x64")
            };
            foreach (string d in candidates)
            {
                if (File.Exists(Path.Combine(d, "sl.interposer.dll"))) return d;
            }
            return null;
        }

        string FindFsrDir()
        {
            string[] candidates = new string[]
            {
                Path.Combine(exeDir, "amd-sdk", "FidelityFX", "bin"),
                Path.Combine(baseDir, "amd-sdk", "FidelityFX", "bin"),
                Path.Combine(Store.HomeDir, "fidelityfx"),
                Path.Combine(localAppData, "victory", "fidelityfx")
            };
            foreach (string d in candidates)
            {
                if (File.Exists(Path.Combine(d, "amd_fidelityfx_framegeneration_dx12.dll"))) return d;
            }
            return null;
        }

        string FindTurkishPack()
        {
            string[] candidates = new string[]
            {
                Path.Combine(exeDir, "turkish-pack", "overrides.pack"),
                Path.Combine(baseDir, "turkish-pack", "overrides.pack"),
                Path.Combine(Store.HomeDir, "turkish-pack", "overrides.pack"),
                Path.Combine(localAppData, "victory", "turkish-pack", "overrides.pack")
            };
            foreach (string f in candidates)
            {
                if (File.Exists(f)) return f;
            }
            return null;
        }

        void RefreshSetupStatus()
        {
            string gameExe = FindGameExe();
            if (gameExe != null)
            {
                gamePathBox.Text = gameExe;
                gamePathBox.ForeColor = TextMain;
            }
            else
            {
                gamePathBox.Text = T(
                    "Bulunamadı — 'Gözat...' ile game_scarlett_master.exe dosyasını seçin",
                    "Not found — click 'Browse...' to select game_scarlett_master.exe"
                );
                gamePathBox.ForeColor = WarnCol;
            }

            bool hasPmex = FindPmexExe() != null;
            bool hasDlss = FindStreamlineDir() != null;
            bool hasFsr = FindFsrDir() != null;
            bool hasTr = FindTurkishPack() != null;

            statusPmexLbl.Text = hasPmex ? "PMex.exe: OK" : T("PMex.exe: Eksik", "PMex.exe: Missing");
            statusPmexLbl.ForeColor = hasPmex ? OkCol : ErrCol;

            statusDlssLbl.Text = hasDlss ? "DLSS: OK" : T("DLSS: Yok", "DLSS: Missing");
            statusDlssLbl.ForeColor = hasDlss ? OkCol : WarnCol;

            statusFsrLbl.Text = hasFsr ? "FSR 3: OK" : T("FSR 3: Yok", "FSR 3: Missing");
            statusFsrLbl.ForeColor = hasFsr ? OkCol : TextDim;

            statusTrLbl.Text = hasTr ? T("TR Paket: OK", "TR Pack: OK") : T("TR Paket: Yok", "TR Pack: None");
            statusTrLbl.ForeColor = hasTr ? OkCol : TextDim;

            playBtn.Enabled = !sdkBusy;
            preloadBtn.Enabled = !sdkBusy;
            getDlssBtn.Enabled = !sdkBusy;
            getFsrBtn.Enabled = !sdkBusy;
        }

        bool BrowseGameExe()
        {
            using (OpenFileDialog dlg = new OpenFileDialog())
            {
                dlg.Title = T("game_scarlett_master.exe dosyasını seçin", "Select game_scarlett_master.exe");
                dlg.Filter = "Xbox Series Game (game_scarlett_master.exe)|game_scarlett_master.exe|Executable (*.exe)|*.exe";
                string cur = FindGameExe();
                if (cur != null)
                {
                    dlg.InitialDirectory = Path.GetDirectoryName(cur);
                    dlg.FileName = Path.GetFileName(cur);
                }
                if (dlg.ShowDialog(this) == DialogResult.OK && File.Exists(dlg.FileName))
                {
                    store.Set("game_exe", dlg.FileName);
                    store.Save();
                    customStatusText = T("Oyun yolu kaydedildi.", "Game executable path saved.");
                    RefreshSetupStatus();
                    UpdateStatusLine();
                    return true;
                }
            }
            return false;
        }

        void DownloadSdkAsync(string kind)
        {
            if (sdkBusy) return;
            string pmexExe = FindPmexExe();
            string scriptName = kind == "dlss" ? "get-nvidia-sdks.ps1" : "get-amd-fsr.ps1";
            string scriptPath = Path.Combine(baseDir, "scripts", scriptName);
            if (!File.Exists(scriptPath)) scriptPath = Path.Combine(exeDir, "scripts", scriptName);

            if (pmexExe == null && !File.Exists(scriptPath))
            {
                MessageBox.Show(
                    this,
                    T("İndirme için PMex.exe veya scripts\\" + scriptName + " bulunamadı.", "Neither PMex.exe nor scripts\\" + scriptName + " was found."),
                    "PMex",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Error
                );
                return;
            }

            sdkBusy = true;
            RefreshSetupStatus();
            customStatusText = kind == "dlss"
                ? T("NVIDIA DLSS SDK indiriliyor (açılan konsol penceresini bekleyin)...", "Downloading NVIDIA DLSS SDK (please wait for the console window)...")
                : T("AMD FSR 3 SDK indiriliyor (açılan konsol penceresini bekleyin)...", "Downloading AMD FSR 3 SDK (please wait for the console window)...");
            UpdateStatusLine();

            ThreadPool.QueueUserWorkItem(delegate
            {
                bool ok = false;
                string err = null;
                try
                {
                    ProcessStartInfo psi;
                    if (pmexExe != null)
                    {
                        psi = new ProcessStartInfo(pmexExe, kind == "dlss" ? "get-dlss" : "get-fsr");
                        psi.EnvironmentVariables["VICTORY_HOME"] = Store.HomeDir;
                        psi.WorkingDirectory = baseDir;
                    }
                    else
                    {
                        string dest = kind == "dlss"
                            ? Path.Combine(exeDir, "nvidia-sdk")
                            : Path.Combine(exeDir, "amd-sdk", "FidelityFX", "bin");
                        psi = new ProcessStartInfo(
                            "powershell.exe",
                            "-NoProfile -ExecutionPolicy Bypass -File \"" + scriptPath + "\" -To \"" + dest + "\""
                        );
                        psi.WorkingDirectory = baseDir;
                    }
                    psi.UseShellExecute = false;
                    using (Process p = Process.Start(psi))
                    {
                        if (p != null)
                        {
                            p.WaitForExit();
                            ok = p.ExitCode == 0;
                        }
                    }
                }
                catch (Exception ex)
                {
                    err = ex.Message;
                }

                try
                {
                    BeginInvoke((MethodInvoker)delegate
                    {
                        sdkBusy = false;
                        if (err != null)
                            customStatusText = T("SDK indirme hatası: ", "SDK download error: ") + err;
                        else if (ok)
                            customStatusText = kind == "dlss"
                                ? T("NVIDIA DLSS SDK indirildi ve hazır.", "NVIDIA DLSS SDK downloaded and ready.")
                                : T("AMD FSR 3 SDK indirildi ve hazır.", "AMD FSR 3 SDK downloaded and ready.");
                        else
                            customStatusText = T("SDK indirme tamamlanamadı (konsol çıktısını kontrol edin).", "SDK download did not complete (check console output).");
                        RefreshSetupStatus();
                        UpdateStatusLine();
                    });
                }
                catch { }
            });
        }

        void PreloadShadersAsync()
        {
            if (sdkBusy) return;
            foreach (string procName in new string[] { "PMex", "victory" })
            {
                if (Process.GetProcessesByName(procName).Length > 0)
                {
                    MessageBox.Show(
                        this,
                        T(
                            "Oyun şu anda zaten çalışıyor (" + procName + ".exe).\nÖn-derleme için önce açık olan oyun penceresini kapatın.",
                            "Game is already running (" + procName + ".exe).\nClose the active window before preloading shaders."
                        ),
                        "PMex",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Warning
                    );
                    return;
                }
            }

            string pmexExe = FindPmexExe();
            if (pmexExe == null)
            {
                MessageBox.Show(
                    this,
                    T("PMex.exe bulunamadı.", "PMex.exe was not found."),
                    "PMex",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Error
                );
                return;
            }

            string gameExe = FindGameExe();
            if (gameExe == null)
            {
                DialogResult pickRes = MessageBox.Show(
                    this,
                    T(
                        "Shader ön-derleme için önce game_scarlett_master.exe dosyasını seçmelisiniz.\nŞimdi gözatmak ister misiniz?",
                        "Select game_scarlett_master.exe first to locate the shader cache folder.\nBrowse now?"
                    ),
                    "PMex",
                    MessageBoxButtons.YesNo,
                    MessageBoxIcon.Question
                );
                if (pickRes != DialogResult.Yes || !BrowseGameExe()) return;
                gameExe = FindGameExe();
                if (gameExe == null) return;
            }

            DialogResult confirm = MessageBox.Show(
                this,
                T(
                    "Tüm shader ve pipeline'lar önceden derlenecek (ilk seferde birkaç dakika sürebilir; konsol penceresi kapatılırsa yapılanlar kaydedilir ve kaldığı yerden devam eder).\n\nBaşlatılsın mı?",
                    "This will pre-translate all shaders and build cached pipelines (may take a few minutes on first run; progress is saved if you close the console window).\n\nStart now?"
                ),
                "PMex — " + T("Shader / PSO Hazırla", "Preload Shaders"),
                MessageBoxButtons.YesNo,
                MessageBoxIcon.Question
            );
            if (confirm != DialogResult.Yes) return;

            string gameDir = Path.GetDirectoryName(gameExe);
            string cacheDir = Path.Combine(Store.HomeDir, "cache");
            string dataDir = CurrentDataDir();
            string configToml = FindConfigToml();
            string rtgiVal = SelectedVal("rtgi");
            Directory.CreateDirectory(Store.HomeDir);
            Directory.CreateDirectory(cacheDir);
            Directory.CreateDirectory(dataDir);

            sdkBusy = true;
            RefreshSetupStatus();
            customStatusText = T(
                "Shader ve pipeline ön-derlemesi çalışıyor (konsol penceresini bekleyin)...",
                "Preloading shaders and pipelines (please wait for the console window)..."
            );
            UpdateStatusLine();

            ThreadPool.QueueUserWorkItem(delegate
            {
                bool ok = false;
                int code = -1;
                string err = null;
                try
                {
                    ProcessStartInfo psi = new ProcessStartInfo(pmexExe, "preload \"" + gameDir + "\"");
                    psi.WorkingDirectory = baseDir;
                    psi.UseShellExecute = false;
                    psi.EnvironmentVariables["VICTORY_HOME"] = Store.HomeDir;
                    psi.EnvironmentVariables["VICTORY_GAME_DIR"] = gameDir;
                    psi.EnvironmentVariables["VICTORY_CACHE_DIR"] = cacheDir;
                    psi.EnvironmentVariables["VICTORY_DATA_DIR"] = dataDir;
                    psi.EnvironmentVariables["VICTORY_PIPELINE_BOOK"] = "1";
                    psi.EnvironmentVariables["VICTORY_ASYNC_PSO_SAVE"] = "1";
                    psi.EnvironmentVariables["VICTORY_RTGI"] = rtgiVal;
                    psi.EnvironmentVariables["VICTORY_THIN_BAKE"] = "2";
                    if (configToml != null)
                    {
                        psi.EnvironmentVariables["VICTORY_CONFIG"] = configToml;
                    }
                    using (Process p = Process.Start(psi))
                    {
                        if (p != null)
                        {
                            p.WaitForExit();
                            code = p.ExitCode;
                            ok = code == 0;
                        }
                    }
                }
                catch (Exception ex)
                {
                    err = ex.Message;
                }

                try
                {
                    BeginInvoke((MethodInvoker)delegate
                    {
                        sdkBusy = false;
                        if (err != null)
                            customStatusText = T("Shader ön-derleme hatası: ", "Shader preload error: ") + err;
                        else if (ok)
                            customStatusText = T("Shader ve pipeline ön-derlemesi tamamlandı!", "Shader and pipeline preload complete!");
                        else
                            customStatusText = T(
                                "Ön-derleme durduruldu (yapılan kısım kaydedildi, kod: " + code + ").",
                                "Preload stopped (progress saved, exit code: " + code + ")."
                            );
                        RefreshSetupStatus();
                        UpdateStatusLine();
                    });
                }
                catch { }
            });
        }

        static int Clamp(int v, int min, int max)
        {
            if (v < min) return min;
            if (v > max) return max;
            return v;
        }

        static int[] ResolveThreads(string mode)
        {
            if (mode == "low") return new int[] { 4, 4, 3, 2 };
            if (mode == "medium") return new int[] { 8, 6, 5, 4 };
            if (mode == "high") return new int[] { 12, 10, 8, 6 };

            int cpus = Math.Max(4, Environment.ProcessorCount);
            int thin = Clamp(cpus / 2, 2, 12);
            int wide = Clamp((cpus * 5) / 12, 2, 10);
            int under = Clamp(cpus / 3, 2, 8);
            int land = Clamp(cpus / 4, 2, 6);
            return new int[] { thin, wide, under, land };
        }

        void UpdateStatusLine()
        {
            if (!string.IsNullOrEmpty(customStatusText))
            {
                statusLabel.Text = customStatusText;
                return;
            }
            string mode = SelectedVal("cpu_threads");
            int[] th = ResolveThreads(mode);
            int cpus = Environment.ProcessorCount;
            statusLabel.Text = isTr
                ? string.Format("CPU: {0} mantıksal çekirdek ({1}: thin={2}, wide={3}, under={4}, land={5})", cpus, mode, th[0], th[1], th[2], th[3])
                : string.Format("CPU: {0} logical threads ({1}: thin={2}, wide={3}, under={4}, land={5})", cpus, mode, th[0], th[1], th[2], th[3]);
        }

        static OptionDef[] BuildOptions()
        {
            return new OptionDef[]
            {
                // General tab
                new OptionDef(
                    "resolution", "Çözünürlük ve Konsol Profili", "Resolution & Console Profile", "1080to1440",
                    new string[] { "1440", "1080to1440", "4k", "series-s" },
                    new string[] {
                        "2560x1440 — Series X Profili (Native 1440p — 12+ GB VRAM)",
                        "1920x1080 -> 1440p — Series X Profili (Önerilen Dengeli)",
                        "3840x2160 (4K) — Series X Profili (Yüksek VRAM)",
                        "1920x1080 — Series S Profili (8 GB VRAM ve Yüksek FPS)"
                    },
                    new string[] {
                        "2560x1440 — Series X Profile (Native 1440p — 12+ GB VRAM)",
                        "1920x1080 -> 1440p — Series X Profile (Recommended Balance)",
                        "3840x2160 (4K) — Series X Profile (High VRAM)",
                        "1920x1080 — Series S Profile (8 GB VRAM & Highest FPS)"
                    },
                    "8 GB ekran kartları için Series S, 10-12 GB kartlar için Series X (1080p->1440p), daha yüksek akıcılık için 1080p önerilir.",
                    "Recommended: Series S for 8 GB GPUs, Series X (1080p->1440p) for 10-12 GB GPUs, or Native 1440p for 12+ GB GPUs.",
                    false
                ),
                new OptionDef(
                    "dlss", "DLSS Süper Çözünürlük", "NVIDIA DLSS Super Resolution", "quality",
                    new string[] { "quality", "balanced", "performance", "dlaa", "off" },
                    new string[] {
                        "Kalite — Quality (%67 İç Çözünürlük, Önerilen)",
                        "Dengeli — Balanced (%58 İç Çözünürlük)",
                        "Performans — Performance (%50 İç Çözünürlük)",
                        "DLAA (%100 Doğal Çözünürlük Keskinleştirme)",
                        "Kapalı (Oyunun Dahili Ölçeklemesi — AMD/Intel GPU)"
                    },
                    new string[] {
                        "Quality (%67 Internal Scale, Recommended)",
                        "Balanced (%58 Internal Scale)",
                        "Performance (%50 Internal Scale)",
                        "DLAA (100% Native Anti-Aliasing)",
                        "Off (Title Built-in Upscaler — AMD/Intel GPUs)"
                    },
                    "RTX kartlarda NVIDIA DLSS kullanır. RTX dışı kartlarda 'Kapalı' seçin (Kare Üretimi için DLSS SDK gereklidir).",
                    "Uses NVIDIA DLSS on RTX GPUs. Select Off on AMD/Intel GPUs. DLSS SDK is required for Frame Generation.",
                    false
                ),
                new OptionDef(
                    "framegen", "Kare Üretimi (Frame Gen)", "Frame Generation", "dlss2x",
                    new string[] { "dlss2x", "fsr2x", "off" },
                    new string[] {
                        "Açık — 2x NVIDIA DLSS FrameGen (RTX 40/50)",
                        "Açık — 2x AMD FSR 3 FrameGen (RTX 20/30 ve Diğerleri)",
                        "Kapalı"
                    },
                    new string[] {
                        "On — 2x NVIDIA DLSS FrameGen (RTX 40/50)",
                        "On — 2x AMD FSR 3 FrameGen (RTX 20/30 & Others)",
                        "Off"
                    },
                    "Her karenin arasına ek kare üretir. RTX 40/50 için DLSS, RTX 20/30 için FSR 3 seçin; tam ekranda en kararlı sonucu verir.",
                    "Generates interpolated frames to double smoothness. Use DLSS on RTX 40/50 or FSR 3 on RTX 20/30. Requires Fullscreen for best stability.",
                    false
                ),
                new OptionDef(
                    "display", "Ekran Modu", "Display Mode", "fullscreen",
                    new string[] { "fullscreen", "windowed" },
                    new string[] {
                        "Tam Ekran (Çerçevesiz — Önerilen)",
                        "Pencereli (Başlıkta Performans Sayacı)"
                    },
                    new string[] {
                        "Fullscreen (Borderless — Recommended)",
                        "Windowed (Shows Telemetry in Title Bar)"
                    },
                    "Pencereli modda Windows DWM zaman zaman DLSS FrameGen'i devre dışı bırakabilir. Normal oynanış için Tam Ekran önerilir.",
                    "Windows DWM may disable DLSS Frame Generation in windowed mode. Fullscreen is recommended.",
                    false
                ),
                new OptionDef(
                    "fps", "Hedef Kare Hızı (FPS)", "Target Base FPS", "60",
                    new string[] { "30", "40", "60", "1000" },
                    new string[] {
                        "30 FPS (Orijinal Simülasyon — En Temiz Işık)",
                        "40 FPS (Dengeli Simülasyon + 80 FPS FrameGen)",
                        "60 FPS (Önerilen — Yüksek Akıcılık)",
                        "Sınırsız (1000 FPS — Kilitsiz)"
                    },
                    new string[] {
                        "30 FPS (Console Simulation Pace — Cleanest Lighting)",
                        "40 FPS (Balanced Simulation + Up to 80 FPS FrameGen)",
                        "60 FPS (Recommended — Smooth Base Target)",
                        "Unlocked (1000 FPS — Uncapped)"
                    },
                    "Temel kare hızını sınırlar (2x FrameGen bunun üzerine eklenir).",
                    "Sets the base simulation frame rate target (2x FrameGen doubles on top of this).",
                    false
                ),
                new OptionDef(
                    "fps_line", "Sol Üst FPS Göstergesi", "Top-Left FPS Overlay", "1",
                    new string[] { "1", "0" },
                    new string[] { "Açık (Canlı FPS Satırı)", "Kapalı" },
                    new string[] { "On (Live FPS Counter)", "Off" },
                    "Tam ekranda sol üstte gerçek ve FrameGen dahil FPS bilgisini gösterir. F1 ile de değiştirilebilir.",
                    "Shows live base & generated FPS in the top-left corner. Can also be toggled with F1.",
                    false
                ),
                new OptionDef(
                    "rtgi", "PMex RTGI (Işın İzlemeli GI)", "PMex RTGI (Screen-Space GI)", "1",
                    new string[] { "2", "1", "0" },
                    new string[] {
                        "Ultra — 12 Yönlü Işın + Güçlü Renk Sıçraması",
                        "Yüksek — 6 Yönlü GTAO + Işın Yürütmeli GI (Önerilen)",
                        "Kapalı — Standart Aydınlatma"
                    },
                    new string[] {
                        "Ultra — 12-Dir Ray March + Strong Color Bleeding",
                        "High — 6-Dir GTAO + Ray-Marched GI (Recommended)",
                        "Off — Standard Lighting"
                    },
                    "Yerel D3D12 SSRTGI aydınlatması. Oyun içinde F1 menüsünden anlık (yeniden başlatmadan) değiştirilebilir.",
                    "Native D3D12 SSRTGI pass (HBIL + GTAO + color bleeding). Toggleable live via F1 in-game.",
                    false
                ),
                new OptionDef(
                    "ambient", "Karanlık Alan Aydınlatması", "Dark Area Ambient Light", "0.8",
                    new string[] { "0", "0.6", "0.8", "1.0", "1.3", "1.6" },
                    new string[] {
                        "Kapalı (0 — En Koyu Gölgeler)",
                        "Koyu Gölgeler (0.6)",
                        "Doğal Denge (0.8 — Önerilen)",
                        "Orta Aydınlık (1.0)",
                        "Aydınlık (1.3)",
                        "En Parlak (1.6)"
                    },
                    new string[] {
                        "Off (0 — Deepest Shadows)",
                        "Darker Interiors (0.6)",
                        "Natural Balance (0.8 — Recommended)",
                        "Slightly Brighter (1.0)",
                        "Bright (1.3)",
                        "Brightest (1.6)"
                    },
                    "Konsol RT kapalıyken iç mekânlardaki dolaylı aydınlatma seviyesini ayarlar.",
                    "Adjusts indirect fill light in shadowed interiors when console BVH RT is off.",
                    false
                ),
                new OptionDef(
                    "profile", "Oyun Kayıt Profili (Save)", "Save Profile", "1",
                    new string[] { "1", "2", "3", "4" },
                    new string[] {
                        "Profil 1 — Ana Kayıtlarım (Otomatik Yedekli)",
                        "Profil 2 — Bağımsız Kayıt 2",
                        "Profil 3 — Bağımsız Kayıt 3",
                        "Profil 4 — Bağımsız Kayıt 4"
                    },
                    new string[] {
                        "Profile 1 — Main Saves (Auto-Backed Up)",
                        "Profile 2 — Isolated Save Slot 2",
                        "Profile 3 — Isolated Save Slot 3",
                        "Profile 4 — Isolated Save Slot 4"
                    },
                    "Her profil kendi kayıt klasörünü kullanır ve başlatmadan önce otomatik yedek alır.",
                    "Each profile uses an independent save directory with automatic pre-launch backup.",
                    false
                ),

                // Advanced tab
                new OptionDef(
                    "textures", "Doku Akış Kalitesi", "Texture Streaming Quality", "ondemand",
                    new string[] { "ondemand", "sharp" },
                    new string[] {
                        "İhtiyaca Göre Yükle — Az RAM/VRAM (Önerilen)",
                        "Tam Mip Zinciri — THIN_BAKE=2 (Yüksek VRAM)"
                    },
                    new string[] {
                        "On-Demand Mips — Lower RAM/VRAM (Recommended)",
                        "Full Mip Chain — THIN_BAKE=2 (High VRAM)"
                    },
                    "İhtiyaca göre yükleme birkaç GB RAM/VRAM tasarrufu sağlar. 16+ GB VRAM'li kartlarda Tam Mip denenebilir.",
                    "On-demand texture mip streaming saves multiple GBs of RAM/VRAM; try Full Mip Chain only on 16+ GB GPUs.",
                    true
                ),
                new OptionDef(
                    "bvh_rt", "Konsol Ray Tracing (BVH)", "Console Ray Tracing (BVH)", "0",
                    new string[] { "0", "ram", "512", "1024", "2048", "4096" },
                    new string[] {
                        "Kapalı — PMex SSRTGI (Önerilen)",
                        "Sadece RAM — 0 MB VRAM (Yavaş)",
                        "Düşük — 512 MB VRAM + RAM Taşma",
                        "Orta — 1 GB VRAM + RAM Taşma",
                        "Yüksek — 2 GB VRAM + RAM Taşma",
                        "Maksimum — 4 GB VRAM (Çok Ağır)"
                    },
                    new string[] {
                        "Off — Use PMex SSRTGI (Recommended)",
                        "RAM Only — 0 MB VRAM (Slow)",
                        "Low — 512 MB VRAM + RAM Spill",
                        "Medium — 1 GB VRAM + RAM Spill",
                        "High — 2 GB VRAM + RAM Spill",
                        "Max — 4 GB VRAM (Heavy)"
                    },
                    "Konsol BVH ışın izlemeyi açar; açıkken SSRTGI devre dışı kalır. Çoğu sistemde Kapalı + PMex SSRTGI önerilir.",
                    "Enables console BVH acceleration structures (disables SSRTGI). Off + SSRTGI is recommended for most GPUs.",
                    true
                ),
                new OptionDef(
                    "vram", "VRAM Bellek Limiti", "VRAM Budget Override", "auto",
                    new string[] { "auto", "8", "10", "12", "16" },
                    new string[] {
                        "Otomatik (Ekran Kartı Bütçesi — Önerilen)",
                        "8 GB Sınırı",
                        "10 GB Sınırı",
                        "12 GB Sınırı",
                        "16 GB Sınırı"
                    },
                    new string[] {
                        "Auto (Windows DXGI GPU Budget — Recommended)",
                        "Cap at 8 GB",
                        "Cap at 10 GB",
                        "Cap at 12 GB",
                        "Cap at 16 GB"
                    },
                    "Arka planda başka ağır GPU uygulamaları varsa VRAM limitini düşürebilirsiniz.",
                    "Lower the VRAM budget manually if heavy background GPU apps share memory.",
                    true
                ),
                new OptionDef(
                    "cpu_threads", "CPU İş Parçacığı (Thread) Profili", "CPU Worker Threads", "auto",
                    new string[] { "auto", "low", "medium", "high" },
                    new string[] {
                        "Otomatik — İşlemci Çekirdek Sayısına Göre (Önerilen)",
                        "Düşük (4-6 Çekirdekli CPU: 4/4/3/2)",
                        "Orta (8 Çekirdek / 16 Thread: 8/6/5/4)",
                        "Yüksek (12+ Çekirdek / 24 Thread: 12/10/8/6)"
                    },
                    new string[] {
                        "Auto — Scaled to Your CPU (Recommended)",
                        "Low (4-6 Core CPUs: 4/4/3/2)",
                        "Medium (8-Core / 16-Thread: 8/6/5/4)",
                        "High (12+ Core / 24-Thread: 12/10/8/6)"
                    },
                    "Arka plan komut çevirisi ve bellek tazeleme thread sayısını işlemcinize göre otomatik ayarlar.",
                    "Scales background translation and refresh worker pools to avoid oversubscribing smaller CPUs.",
                    true
                ),
                new OptionDef(
                    "priority", "İşlemci Önceliği", "Process Priority", "above",
                    new string[] { "above", "high", "normal" },
                    new string[] { "Normalin Üstü (Önerilen)", "Yüksek (High)", "Normal" },
                    new string[] { "Above Normal (Recommended)", "High", "Normal" },
                    "Arka plan programlarının kare hazırlama süresini etkilemesini azaltır.",
                    "Reduces background OS interference during frame submission.",
                    true
                ),
                new OptionDef(
                    "turkish", "Türkçe Dil Paketi", "Turkish Localization Pack", "1",
                    new string[] { "1", "0" },
                    new string[] {
                        "Açık — Tam Türkçe (overrides.pack Varsa)",
                        "Kapalı — Orijinal Dil"
                    },
                    new string[] {
                        "On — Live Turkish Pack (If overrides.pack Present)",
                        "Off — Original Game Language"
                    },
                    "Orijinal .rpf dosyalarına dokunmadan overrides.pack varsa canlı Türkçe yamayı yükler.",
                    "Loads live Turkish overrides from overrides.pack without modifying game files.",
                    true
                ),
                new OptionDef(
                    "sparse_win", "Seyrek Pencere Belleği", "Sparse Window Memory", "0",
                    new string[] { "0", "overflow", "all" },
                    new string[] {
                        "Kapalı — Standart Pencere (Önerilen)",
                        "Taşan Pencereler — Dengeli RAM Tasarrufu",
                        "Tüm Pencereler (Deneysel)"
                    },
                    new string[] {
                        "Off — Standard Windows (Recommended)",
                        "Overflow — Balanced RAM Savings",
                        "All Windows (Experimental)"
                    },
                    "64 KiB seyrek bloklarla bellek pencereleri ayırır (VICTORY_SPARSE_WINDOWS).",
                    "Allocates LOOSE shadow windows with 64 KiB sparse backing (VICTORY_SPARSE_WINDOWS).",
                    true
                ),
                new OptionDef(
                    "gpu_resident", "GPU Yerleşik Bellek (Deneysel)", "GPU-Resident Memory (Exp.)", "0",
                    new string[] { "0", "1" },
                    new string[] { "Kapalı — Klasik Kopyalama (Önerilen)", "Açık (Deneysel)" },
                    new string[] { "Off — Classic Shadow Copies (Recommended)", "On (Experimental)" },
                    "GPU bloklarını kartta tutarak kopya yükünü azaltmayı dener (VICTORY_GPU_RESIDENT).",
                    "Keeps active GPU 64 KiB blocks card-resident to reduce copies (VICTORY_GPU_RESIDENT).",
                    true
                ),
                new OptionDef(
                    "gpu_ro_split", "GPU Salt-Okunur Bölme (Deneysel)", "GPU Read-Only Split (Exp.)", "0",
                    new string[] { "0", "1" },
                    new string[] { "Kapalı (Önerilen)", "Açık (Deneysel)" },
                    new string[] { "Off (Recommended)", "On (Experimental)" },
                    "Salt-okunur GPU bölgelerini geri kopyalamadan hariç tutar (VICTORY_GPU_READONLY_SPLIT).",
                    "Excludes console GPU read-only ranges from readback merge (VICTORY_GPU_READONLY_SPLIT).",
                    true
                ),
                new OptionDef(
                    "bar_windows", "ReBAR Pencereler (Deneysel)", "ReBAR Windows (Exp.)", "0",
                    new string[] { "0", "512" },
                    new string[] { "Kapalı (Önerilen)", "Açık — 512 MB ReBAR (Deneysel)" },
                    new string[] { "Off (Recommended)", "On — 512 MB ReBAR (Experimental)" },
                    "Pencereleri doğrudan ReBAR VRAM üzerine koyar (VICTORY_WINDOWS_BAR_MB).",
                    "Places memory windows into CPU-visible ReBAR VRAM (VICTORY_WINDOWS_BAR_MB).",
                    true
                )
            };
        }

        void UpdateDependentStates()
        {
            bool dlssOn = SelectedVal("dlss") != "off";
            combos["framegen"].Enabled = dlssOn;
            bool bvhOn = SelectedVal("bvh_rt") != "0";
            combos["rtgi"].Enabled = !bvhOn;
            combos["ambient"].Enabled = !bvhOn;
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
            customStatusText = null;
            UpdateDependentStates();
            UpdateStatusLine();
            lastFocusedOpt = opt;
            hintLabel.Text = opt.GetHint(isTr);
        }

        string CurrentDataDir()
        {
            string prof = SelectedVal("profile");
            if (prof == "1")
                return Path.Combine(localAppData, "victory", "data");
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
                link.SetWorkingDirectory(exeDir);
                link.SetDescription("PMex Launcher");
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
                string sm = Path.Combine(baseDir, "smooth-motion.ps1");
                if (!File.Exists(sm) && parentOfBase != null)
                    sm = Path.Combine(parentOfBase, "smooth-motion.ps1");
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
                        T(
                            "Oyun şu anda zaten çalışıyor (" + procName + ".exe).\nYeni ayarlarla başlatmak için önce açık olan pencereyi kapatın.",
                            "Game is already running (" + procName + ".exe).\nClose the active window before launching with new settings."
                        ),
                        "PMex",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Warning
                    );
                    return;
                }
            }

            string pmexExe = FindPmexExe();
            if (pmexExe == null)
            {
                MessageBox.Show(
                    this,
                    T(
                        "PMex.exe bulunamadı.\nBaşlatıcıyla aynı klasörde (veya bin\\ içinde) PMex.exe olmalıdır.",
                        "PMex.exe was not found.\nMake sure PMex.exe is next to PMexLauncher.exe (or in bin\\)."
                    ),
                    "PMex",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Error
                );
                return;
            }

            string gameExe = FindGameExe();
            if (gameExe == null)
            {
                DialogResult pickRes = MessageBox.Show(
                    this,
                    T(
                        "Oyun dosyası (game_scarlett_master.exe) otomatik bulunamadı.\nŞimdi gözatıp seçmek ister misiniz?",
                        "game_scarlett_master.exe was not found automatically.\nWould you like to browse and select it now?"
                    ),
                    "PMex",
                    MessageBoxButtons.YesNo,
                    MessageBoxIcon.Question
                );
                if (pickRes != DialogResult.Yes || !BrowseGameExe()) return;
                gameExe = FindGameExe();
                if (gameExe == null) return;
            }

            string dlss = SelectedVal("dlss");
            string fg = dlss == "off" ? "off" : SelectedVal("framegen");
            string streamlineDir = FindStreamlineDir();
            string fsrDir = FindFsrDir();

            if (dlss != "off" && streamlineDir == null)
            {
                DialogResult r = MessageBox.Show(
                    this,
                    T(
                        "DLSS seçili ancak NVIDIA Streamline SDK bulunamadı.\n\n• Evet: Şimdi resmi NVIDIA GitHub üzerinden indir (~70 MB)\n• Hayır: DLSS / FrameGen olmadan devam et\n• İptal: Geri dön",
                        "DLSS is selected, but NVIDIA Streamline SDK was not found.\n\n• Yes: Download from official NVIDIA GitHub now (~70 MB)\n• No: Continue without DLSS / FrameGen\n• Cancel: Go back"
                    ),
                    "PMex — NVIDIA DLSS SDK",
                    MessageBoxButtons.YesNoCancel,
                    MessageBoxIcon.Question
                );
                if (r == DialogResult.Cancel) return;
                if (r == DialogResult.Yes) { DownloadSdkAsync("dlss"); return; }
                dlss = "off";
                fg = "off";
            }
            else if (fg == "fsr2x" && fsrDir == null)
            {
                DialogResult r = MessageBox.Show(
                    this,
                    T(
                        "AMD FSR 3 FrameGen seçili ancak FidelityFX SDK bulunamadı.\n\n• Evet: Şimdi resmi AMD GitHub üzerinden indir (~30 MB)\n• Hayır: FrameGen olmadan devam et\n• İptal: Geri dön",
                        "AMD FSR 3 FrameGen is selected, but FidelityFX SDK was not found.\n\n• Yes: Download from official AMD GitHub now (~30 MB)\n• No: Continue without FrameGen\n• Cancel: Go back"
                    ),
                    "PMex — AMD FSR 3 SDK",
                    MessageBoxButtons.YesNoCancel,
                    MessageBoxIcon.Question
                );
                if (r == DialogResult.Cancel) return;
                if (r == DialogResult.Yes) { DownloadSdkAsync("fsr"); return; }
                fg = "off";
            }

            store.Save();

            string resChoice = SelectedVal("resolution");
            bool seriesS = resChoice == "series-s";
            string resArg = seriesS ? "1440" : resChoice;
            string display = SelectedVal("display");
            string fps = SelectedVal("fps");
            string fpsLine = SelectedVal("fps_line");
            string textures = SelectedVal("textures");
            string bvhRt = SelectedVal("bvh_rt");
            bool bvhOn = bvhRt != "0";
            string bvhCardMb = bvhRt == "ram" ? "0" : bvhRt;
            string rtgi = SelectedVal("rtgi");
            string ambient = SelectedVal("ambient");
            string vram = SelectedVal("vram");
            string cpuMode = SelectedVal("cpu_threads");
            int[] threads = ResolveThreads(cpuMode);
            string sparseWin = SelectedVal("sparse_win");
            string gpuResident = SelectedVal("gpu_resident");
            string gpuRoSplit = SelectedVal("gpu_ro_split");
            string barWindows = SelectedVal("bar_windows");
            string turkish = SelectedVal("turkish");
            string profile = SelectedVal("profile");
            string priority = SelectedVal("priority");

            string gameDir = Path.GetDirectoryName(gameExe);
            string cacheDir = Path.Combine(Store.HomeDir, "cache");
            string dataDir = CurrentDataDir();
            string configToml = FindConfigToml();
            string trPack = FindTurkishPack();

            Directory.CreateDirectory(Store.HomeDir);
            Directory.CreateDirectory(cacheDir);
            Directory.CreateDirectory(dataDir);

            customStatusText = T("Kayıt yedekleniyor ve PMex hazırlanıyor...", "Backing up saves and launching PMex...");
            UpdateStatusLine();
            Application.DoEvents();

            BackupSaves(dataDir, profile);
            DisableDriverSmoothMotion();

            string fgMenuVal = fg == "off" ? "0" : "2";
            string fgTypeVal = fg == "fsr2x" ? "fsr" : "dlss";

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
            menuLines.Add("VICTORY_BVH_BUILDER=" + (bvhOn ? "1" : ""));
            menuLines.Add("VICTORY_MEMORY_CARD_MB=" + (bvhOn ? bvhCardMb : ""));
            menuLines.Add("VICTORY_RTGI=" + rtgi);
            menuLines.Add("VICTORY_AMBIENT=" + ambient);
            menuLines.Add("VICTORY_MOUSE_LOOK=1");
            menuLines.Add("VICTORY_MOUSE_SENS=1.0");
            menuLines.Add("VICTORY_PLACED_ORDER=1");
            menuLines.Add("VICTORY_PIPELINE_WAIT_MS=16");
            menuLines.Add("VICTORY_THIN_BAKE=2");
            menuLines.Add("VICTORY_TEXTURES_IN_PC=1");
            menuLines.Add("VICTORY_FIRST_HOLD=1");
            menuLines.Add("VICTORY_FAULT_UNLOCKED=1");
            menuLines.Add("VICTORY_LEVELS_ON_DEMAND=" + (textures == "ondemand" ? "1" : "0"));
            menuLines.Add("VICTORY_SPARES_BY_HEADROOM=1");
            menuLines.Add("VICTORY_SLOT_EVICT=1");
            menuLines.Add("VICTORY_BUDGET_PACK=1");
            menuLines.Add("VICTORY_ALLOCATOR_TRIM=1");
            menuLines.Add("VICTORY_THIN_THREADS=" + threads[0]);
            menuLines.Add("VICTORY_WIDE_THREADS=" + threads[1]);
            menuLines.Add("VICTORY_UNDER_THREADS=" + threads[2]);
            menuLines.Add("VICTORY_LAND_THREADS=" + threads[3]);
            menuLines.Add("VICTORY_REFRESH_SET=1");
            menuLines.Add("VICTORY_TITLE_WRITE_RANGE=1");
            menuLines.Add("VICTORY_UNDER_PARTS=1");
            menuLines.Add("VICTORY_SEND_THREAD=1");
            menuLines.Add("VICTORY_REFRESH_PROBE_US=300");
            menuLines.Add("VICTORY_DECLARE_ACROSS_LISTS=1");
            menuLines.Add("VICTORY_CARD_UAV_POOL=1");
            menuLines.Add("VICTORY_BAR_HEAP_POOL=1");
            menuLines.Add("VICTORY_ASYNC_PSO_SAVE=1");
            menuLines.Add("VICTORY_TEXTURE_RETRY=1");
            menuLines.Add("VICTORY_TEXSPK_PASS_MS=20");
            menuLines.Add("VICTORY_TEXTURE_CATCHUP=1");
            menuLines.Add("VICTORY_TEXTURE_ROOM_PERCENT=88");
            menuLines.Add("VICTORY_SWEEP_WRAP=1");
            menuLines.Add("VICTORY_CUT_TABLES=1");
            menuLines.Add("VICTORY_LIST_ALIAS_EXACT=1");
            if (vram != "auto")
            {
                int vramMb = int.Parse(vram) * 1024;
                menuLines.Add("VICTORY_VRAM_BUDGET_MB=" + vramMb);
            }
            menuLines.Add("VICTORY_SPARSE_WINDOWS=" + sparseWin);
            if (sparseWin != "0")
            {
                menuLines.Add("VICTORY_SPARSE_WINDOWS_MB=1024");
            }
            menuLines.Add("VICTORY_GPU_RESIDENT=" + gpuResident);
            menuLines.Add("VICTORY_GPU_READONLY_SPLIT=" + gpuRoSplit);
            menuLines.Add("VICTORY_WINDOWS_BAR_MB=" + barWindows);
            menuLines.Add("VICTORY_ALLOCATOR_TRIM_S=10");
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
            if (bvhOn)
            {
                args.Add("--set"); args.Add("VICTORY_BVH_BUILDER=1");
                args.Add("--set"); args.Add("VICTORY_MEMORY_CARD_MB=" + bvhCardMb);
            }
            args.Add("--set"); args.Add("VICTORY_RTGI=" + rtgi);
            args.Add("--set"); args.Add("VICTORY_AMBIENT=" + ambient);
            args.Add("--set"); args.Add("VICTORY_MOUSE_LOOK=1");
            args.Add("--set"); args.Add("VICTORY_MOUSE_SENS=1.0");
            args.Add("--set"); args.Add("VICTORY_PLACED_ORDER=1");
            args.Add("--set"); args.Add("VICTORY_PIPELINE_WAIT_MS=16");
            args.Add("--set"); args.Add("VICTORY_THIN_BAKE=2");
            args.Add("--set"); args.Add("VICTORY_TEXTURES_IN_PC=1");
            args.Add("--set"); args.Add("VICTORY_FIRST_HOLD=1");
            args.Add("--set"); args.Add("VICTORY_FAULT_UNLOCKED=1");
            args.Add("--set"); args.Add("VICTORY_LEVELS_ON_DEMAND=" + (textures == "ondemand" ? "1" : "0"));
            args.Add("--set"); args.Add("VICTORY_SPARES_BY_HEADROOM=1");
            args.Add("--set"); args.Add("VICTORY_SLOT_EVICT=1");
            args.Add("--set"); args.Add("VICTORY_BUDGET_PACK=1");
            args.Add("--set"); args.Add("VICTORY_ALLOCATOR_TRIM=1");
            args.Add("--set"); args.Add("VICTORY_THIN_THREADS=" + threads[0]);
            args.Add("--set"); args.Add("VICTORY_WIDE_THREADS=" + threads[1]);
            args.Add("--set"); args.Add("VICTORY_UNDER_THREADS=" + threads[2]);
            args.Add("--set"); args.Add("VICTORY_LAND_THREADS=" + threads[3]);
            args.Add("--set"); args.Add("VICTORY_REFRESH_SET=1");
            args.Add("--set"); args.Add("VICTORY_TITLE_WRITE_RANGE=1");
            args.Add("--set"); args.Add("VICTORY_UNDER_PARTS=1");
            args.Add("--set"); args.Add("VICTORY_SEND_THREAD=1");
            args.Add("--set"); args.Add("VICTORY_REFRESH_PROBE_US=300");
            args.Add("--set"); args.Add("VICTORY_DECLARE_ACROSS_LISTS=1");
            args.Add("--set"); args.Add("VICTORY_CARD_UAV_POOL=1");
            args.Add("--set"); args.Add("VICTORY_BAR_HEAP_POOL=1");
            args.Add("--set"); args.Add("VICTORY_ASYNC_PSO_SAVE=1");
            args.Add("--set"); args.Add("VICTORY_TEXTURE_RETRY=1");
            args.Add("--set"); args.Add("VICTORY_TEXSPK_PASS_MS=20");
            args.Add("--set"); args.Add("VICTORY_TEXTURE_CATCHUP=1");
            args.Add("--set"); args.Add("VICTORY_TEXTURE_ROOM_PERCENT=88");
            args.Add("--set"); args.Add("VICTORY_SWEEP_WRAP=1");
            args.Add("--set"); args.Add("VICTORY_CUT_TABLES=1");
            args.Add("--set"); args.Add("VICTORY_LIST_ALIAS_EXACT=1");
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
            args.Add("--set"); args.Add("VICTORY_SPARSE_WINDOWS=" + sparseWin);
            if (sparseWin != "0")
            {
                args.Add("--set"); args.Add("VICTORY_SPARSE_WINDOWS_MB=1024");
            }
            args.Add("--set"); args.Add("VICTORY_GPU_RESIDENT=" + gpuResident);
            args.Add("--set"); args.Add("VICTORY_GPU_READONLY_SPLIT=" + gpuRoSplit);
            args.Add("--set"); args.Add("VICTORY_WINDOWS_BAR_MB=" + barWindows);
            args.Add("--set"); args.Add("VICTORY_ALLOCATOR_TRIM_S=10");
            if (profile != "1")
            {
                args.Add("--set"); args.Add("\"VICTORY_GAMERTAG=Player " + profile + "\"");
            }

            ProcessStartInfo psi = new ProcessStartInfo(pmexExe, string.Join(" ", args.ToArray()));
            psi.WorkingDirectory = baseDir;
            psi.UseShellExecute = false;
            psi.EnvironmentVariables["VICTORY_HOME"] = Store.HomeDir;
            psi.EnvironmentVariables["VICTORY_GAME_DIR"] = gameDir;
            psi.EnvironmentVariables["VICTORY_CACHE_DIR"] = cacheDir;
            psi.EnvironmentVariables["VICTORY_DATA_DIR"] = dataDir;
            psi.EnvironmentVariables["VICTORY_TURKISH"] = turkish;
            if (configToml != null)
            {
                psi.EnvironmentVariables["VICTORY_CONFIG"] = configToml;
            }
            if (streamlineDir != null)
            {
                psi.EnvironmentVariables["VICTORY_STREAMLINE_DIR"] = streamlineDir;
            }
            if (trPack != null && turkish == "1")
            {
                psi.EnvironmentVariables["VICTORY_TURKISH_PACK"] = trPack;
            }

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
                MessageBox.Show(this, T("Oyun başlatılamadı:\n", "Failed to launch game:\n") + ex.Message, "PMex", MessageBoxButtons.OK, MessageBoxIcon.Error);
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
