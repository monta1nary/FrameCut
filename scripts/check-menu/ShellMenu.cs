using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

// Builds the same classic context menu Explorer shows for a selection of files
// (Shell's default context menu), lists the FrameCut submenu and runs an item.
public static class ShellMenu
{
    [ComImport, Guid("000214E6-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellFolder
    {
        void ParseDisplayName(IntPtr hwnd, IntPtr pbc, [MarshalAs(UnmanagedType.LPWStr)] string name, IntPtr eaten, out IntPtr pidl, IntPtr attrs);
        void EnumObjects(IntPtr hwnd, int flags, out IntPtr ppenum);
        void BindToObject(IntPtr pidl, IntPtr pbc, ref Guid riid, out IntPtr ppv);
        void BindToStorage(IntPtr pidl, IntPtr pbc, ref Guid riid, out IntPtr ppv);
        [PreserveSig] int CompareIDs(IntPtr lParam, IntPtr p1, IntPtr p2);
        void CreateViewObject(IntPtr hwnd, ref Guid riid, out IntPtr ppv);
        void GetAttributesOf(uint cidl, [MarshalAs(UnmanagedType.LPArray)] IntPtr[] apidl, ref uint rgf);
        void GetUIObjectOf(IntPtr hwnd, uint cidl, [MarshalAs(UnmanagedType.LPArray)] IntPtr[] apidl, ref Guid riid, IntPtr rgf, out IntPtr ppv);
    }

    [ComImport, Guid("000214e4-0000-0000-c000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IContextMenu
    {
        [PreserveSig] int QueryContextMenu(IntPtr hmenu, uint index, uint first, uint last, uint flags);
        [PreserveSig] int InvokeCommand(ref CMINVOKECOMMANDINFOEX info);
        [PreserveSig] int GetCommandString(UIntPtr id, uint type, IntPtr reserved, StringBuilder name, int cch);
    }

    [ComImport, Guid("bcfce0a0-ec17-11d0-8d10-00a0c90f2719"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IContextMenu3
    {
        [PreserveSig] int QueryContextMenu(IntPtr hmenu, uint index, uint first, uint last, uint flags);
        [PreserveSig] int InvokeCommand(ref CMINVOKECOMMANDINFOEX info);
        [PreserveSig] int GetCommandString(UIntPtr id, uint type, IntPtr reserved, StringBuilder name, int cch);
        [PreserveSig] int HandleMenuMsg(uint msg, IntPtr w, IntPtr l);
        [PreserveSig] int HandleMenuMsg2(uint msg, IntPtr w, IntPtr l, out IntPtr result);
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct CMINVOKECOMMANDINFOEX
    {
        public int cbSize; public uint fMask; public IntPtr hwnd; public IntPtr lpVerb;
        [MarshalAs(UnmanagedType.LPStr)] public string lpParameters;
        [MarshalAs(UnmanagedType.LPStr)] public string lpDirectory;
        public int nShow; public uint dwHotKey; public IntPtr hIcon;
        [MarshalAs(UnmanagedType.LPStr)] public string lpTitle;
        public IntPtr lpVerbW;
        public string lpParametersW; public string lpDirectoryW; public string lpTitleW;
        public int ptX, ptY;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct MENUITEMINFO
    {
        public int cbSize; public uint fMask; public uint fType; public uint fState; public uint wID;
        public IntPtr hSubMenu; public IntPtr hbmpChecked; public IntPtr hbmpUnchecked; public IntPtr dwItemData;
        public IntPtr dwTypeData; public uint cch; public IntPtr hbmpItem;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern int SHParseDisplayName(string name, IntPtr bc, out IntPtr pidl, uint sfgao, out uint psfgao);
    [DllImport("shell32.dll")] static extern int SHBindToParent(IntPtr pidl, ref Guid riid, out IntPtr ppv, out IntPtr child);
    [DllImport("user32.dll")] static extern IntPtr CreatePopupMenu();
    [DllImport("user32.dll")] static extern bool DestroyMenu(IntPtr h);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool GetMenuItemInfoW(IntPtr h, uint item, bool byPos, ref MENUITEMINFO mii);

    const uint MIIM_ID = 2, MIIM_SUBMENU = 4, MIIM_STRING = 0x40, MIIM_BITMAP = 0x80, MIIM_FTYPE = 0x100;
    const uint WM_INITMENUPOPUP = 0x117;
    const uint FIRST = 1;

    class Entry { public string Text; public uint Id; public IntPtr Sub; public IntPtr Bitmap; }

    static List<Entry> Items(IntPtr menu)
    {
        var list = new List<Entry>();
        int n = GetMenuItemCount(menu);
        for (uint i = 0; i < n; i++)
        {
            var mii = new MENUITEMINFO { cbSize = Marshal.SizeOf(typeof(MENUITEMINFO)), fMask = MIIM_ID | MIIM_SUBMENU | MIIM_STRING | MIIM_FTYPE | MIIM_BITMAP };
            GetMenuItemInfoW(menu, i, true, ref mii);
            string text = "";
            if (mii.cch > 0)
            {
                mii.cch++;
                IntPtr buf = Marshal.AllocHGlobal((int)mii.cch * 2);
                mii.dwTypeData = buf;
                GetMenuItemInfoW(menu, i, true, ref mii);
                text = Marshal.PtrToStringUni(buf);
                Marshal.FreeHGlobal(buf);
            }
            list.Add(new Entry { Text = text, Id = mii.wID, Sub = mii.hSubMenu, Bitmap = mii.hbmpItem });
        }
        return list;
    }

    static IContextMenu Build(string[] files, out IntPtr menu)
    {
        var pidls = new IntPtr[files.Length];
        IShellFolder parent = null;
        Guid iidFolder = typeof(IShellFolder).GUID;
        for (int k = 0; k < files.Length; k++)
        {
            IntPtr abs; uint attrs;
            int hr = SHParseDisplayName(files[k], IntPtr.Zero, out abs, 0, out attrs);
            if (hr != 0) throw new Exception("SHParseDisplayName " + files[k] + ": 0x" + hr.ToString("x"));
            IntPtr ppv, child;
            Marshal.ThrowExceptionForHR(SHBindToParent(abs, ref iidFolder, out ppv, out child));
            if (parent == null) parent = (IShellFolder)Marshal.GetObjectForIUnknown(ppv);
            pidls[k] = child;
        }
        Guid iidMenu = typeof(IContextMenu).GUID;
        IntPtr pcm;
        parent.GetUIObjectOf(IntPtr.Zero, (uint)pidls.Length, pidls, ref iidMenu, IntPtr.Zero, out pcm);
        var cm = (IContextMenu)Marshal.GetObjectForIUnknown(pcm);
        menu = CreatePopupMenu();
        int q = cm.QueryContextMenu(menu, 0, FIRST, 0x7FFF, 0);
        if (q < 0) throw new Exception("QueryContextMenu 0x" + q.ToString("x"));
        return cm;
    }

    static List<Entry> Submenu(IContextMenu cm, IntPtr menu, out bool found)
    {
        found = false;
        int pos = 0;
        foreach (var e in Items(menu))
        {
            if (e.Text.Replace("&", "") == "FrameCut" && e.Sub != IntPtr.Zero)
            {
                found = true;
                {
                    var cm3 = cm as IContextMenu3;
                    IntPtr res;
                    if (cm3 != null) cm3.HandleMenuMsg2(WM_INITMENUPOPUP, e.Sub, (IntPtr)pos, out res);
                }
                return Items(e.Sub);
            }
            pos++;
        }
        return new List<Entry>();
    }

    /// The FrameCut submenu's item texts, or null when there is no FrameCut entry.
    public static string[] List(string[] files)
    {
        IntPtr menu;
        var cm = Build(files, out menu);
        bool found;
        var sub = Submenu(cm, menu, out found);
        DestroyMenu(menu);
        if (!found) return null;
        var texts = new List<string>();
        foreach (var e in sub) texts.Add(e.Text);
        return texts.ToArray();
    }

    /// How many top-level entries are called this (to see that an old one is gone).
    public static int CountTop(string[] files, string text)
    {
        IntPtr menu;
        Build(files, out menu);
        int n = Items(menu).FindAll(e => e.Text.Replace("&", "") == text).Count;
        DestroyMenu(menu);
        return n;
    }

    /// The icons the shell put on the FrameCut entry and its items, saved as PNG
    /// files into `dir`. Returns one line per entry: its text and the file, or "нет".
    public static string[] SaveIcons(string[] files, string dir)
    {
        IntPtr menu;
        var cm = Build(files, out menu);
        var lines = new List<string>();
        var top = Items(menu).Find(e => e.Text.Replace("&", "") == "FrameCut");
        bool found;
        var sub = Submenu(cm, menu, out found);
        var all = new List<Entry>();
        if (top != null) all.Add(top);
        all.AddRange(sub);
        int k = 0;
        foreach (var e in all)
        {
            string line = e.Text + ": ";
            // -1 (HBMMENU_CALLBACK) and the small HBMMENU_* values (1..11) are not
            // bitmaps; a real handle may look negative once sign-extended.
            long v = (long)e.Bitmap;
            if (v != 0 && v != -1 && !(v > 0 && v <= 11))
            {
                string path = System.IO.Path.Combine(dir, "menu-icon-" + (k++) + ".png");
                using (var bmp = System.Drawing.Image.FromHbitmap(e.Bitmap)) { bmp.Save(path); line += bmp.Width + "x" + bmp.Height + " -> " + path; }
            }
            else line += e.Bitmap == IntPtr.Zero ? "нет" : "рисуется самим меню (" + e.Bitmap + ")";
            lines.Add(line);
        }
        DestroyMenu(menu);
        return lines.ToArray();
    }

    /// Runs the submenu item with this text the way Explorer does.
    public static void Invoke(string[] files, string item)
    {
        IntPtr menu;
        var cm = Build(files, out menu);
        bool found;
        var sub = Submenu(cm, menu, out found);
        Entry hit = sub.Find(e => e.Text == item);
        if (hit == null) throw new Exception("no item " + item);
        var info = new CMINVOKECOMMANDINFOEX();
        info.cbSize = Marshal.SizeOf(typeof(CMINVOKECOMMANDINFOEX));
        info.fMask = 0x4000; // CMIC_MASK_UNICODE
        info.lpVerb = (IntPtr)(hit.Id - FIRST);
        info.lpVerbW = (IntPtr)(hit.Id - FIRST);
        info.nShow = 1;
        int hr = cm.InvokeCommand(ref info);
        DestroyMenu(menu);
        if (hr != 0) throw new Exception("InvokeCommand 0x" + hr.ToString("x"));
    }
}
