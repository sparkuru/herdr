// Built by isolated_paste.ps1 with the .NET Framework C# compiler.
// One executable, three processes: controller, outer console control, pane shell.
using System;
using System.ComponentModel;
using System.Globalization;
using System.Diagnostics;
using System.IO;
using System.IO.MemoryMappedFiles;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

static class PasteProbe
{
    const string Kernel = "kernel32.dll";
    static readonly IntPtr Zero = IntPtr.Zero;
    static readonly string Root = AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\');
    static string Session;
    static readonly string Self = Path.Combine(Root, "receiver.exe");
    static readonly string Trace = Path.Combine(Root, "transport");
    const string Begin = "\x1b[200~", End = "\x1b[201~";
    const string Report = "\x1b[17;29;0;1;8;1_\x1b[13;28;10;1;8;1_\x1b[13;28;10;0;8;1_\x1b[17;29;0;0;0;1_";
    const int Capacity = 65536;
    static string stage = "init";

    [StructLayout(LayoutKind.Sequential)]
    struct Startup
    {
        public int size;
        public IntPtr reserved, desktop, title;
        public int x, y, width, height, cols, rows, fill, flags;
        public short show, reservedSize;
        public IntPtr reservedData, stdin, stdout, stderr, attributes;
    }
    struct Child { public IntPtr process, thread; public int pid, tid; }
    [StructLayout(LayoutKind.Explicit, Size=20)]
    struct Record
    {
        [FieldOffset(0)] public ushort type;
        [FieldOffset(4)] public int down;
        [FieldOffset(8)] public ushort repeat;
        [FieldOffset(14)] public ushort unicode;
    }

    [DllImport(Kernel, SetLastError=true)] static extern bool CreatePipe(out IntPtr read, out IntPtr write, IntPtr sa, int size);
    [DllImport(Kernel)] static extern int CreatePseudoConsole(int coord, IntPtr input, IntPtr output, int flags, out IntPtr console);
    [DllImport(Kernel)] static extern void ClosePseudoConsole(IntPtr console);
    [DllImport(Kernel, CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
    [DllImport(Kernel, CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern int GetModuleFileNameW(IntPtr module, StringBuilder name, int size);
    [DllImport(Kernel, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr GetProcAddress(IntPtr module, string name);
    [DllImport(Kernel)] static extern bool FreeLibrary(IntPtr module);
    [DllImport(Kernel, SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport(Kernel, SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list, int flags, IntPtr key, IntPtr value, IntPtr size, IntPtr prev, IntPtr ret);
    [DllImport(Kernel)] static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport(Kernel, CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)] static extern bool CreateProcessW(string exe, StringBuilder args, IntPtr ps, IntPtr ts, bool inherit, int flags, IntPtr env, string cwd, ref Startup startup, out Child child);
    [DllImport(Kernel, SetLastError=true)] static extern IntPtr CreateJobObjectW(IntPtr sa, IntPtr name);
    [DllImport(Kernel, SetLastError=true)] static extern bool SetInformationJobObject(IntPtr job, int kind, byte[] info, int size);
    [DllImport(Kernel, SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport(Kernel, SetLastError=true)] static extern bool TerminateProcess(IntPtr process, int code);
    [DllImport(Kernel, SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
    [DllImport(Kernel, SetLastError=true)] static extern uint WaitForSingleObject(IntPtr obj, int ms);
    [DllImport(Kernel, SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport(Kernel, SetLastError=true)] static extern bool ProcessIdToSessionId(int pid, out uint id);
    [DllImport(Kernel)] static extern bool CloseHandle(IntPtr handle);
    [DllImport(Kernel, SetLastError=true)] static extern IntPtr GetStdHandle(int id);
    [DllImport(Kernel, SetLastError=true)] static extern bool SetStdHandle(int id, IntPtr handle);
    [DllImport(Kernel, CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security,
                                    uint disposition, uint flags, IntPtr template);
    [DllImport(Kernel, SetLastError=true)] static extern uint GetConsoleProcessList([Out] int[] ids, uint count);
    [DllImport(Kernel, SetLastError=true)] static extern bool GetConsoleMode(IntPtr handle, out int mode);
    [DllImport(Kernel, ExactSpelling=true, SetLastError=true)]
    static extern bool ReadConsoleW(IntPtr input, [Out] byte[] data, int units, out int read, IntPtr control);
    [DllImport(Kernel, SetLastError=true)] static extern bool SetConsoleMode(IntPtr h, int mode);
    [DllImport(Kernel, SetLastError=true)] static extern bool ReadConsoleInputW(IntPtr h, [Out] Record[] items, int n, out int read);
    [DllImport(Kernel, SetLastError=true)] static extern bool ReadFile(IntPtr h, [Out] byte[] data, int n, out int read, IntPtr ov);
    [DllImport(Kernel, SetLastError=true)] static extern bool WriteFile(IntPtr h, byte[] data, int n, out int written, IntPtr ov);

    static void Check(bool ok) { if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error()); }
    static void Close(ref IntPtr h) { if (h != Zero) { CloseHandle(h); h = Zero; } }
    static void Send(IntPtr h, string text)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(text);
        int count;
        Check(WriteFile(h, bytes, bytes.Length, out count, Zero));
        if (count != bytes.Length) throw new EndOfStreamException();
    }

    static void LoadSession(string expected)
    {
        Session = File.ReadAllText(Path.Combine(Root, "session.id"));
        Guid nonce;
        if (!Session.StartsWith("paste", StringComparison.Ordinal) ||
            !Guid.TryParseExact(Session.Substring(5), "N", out nonce) ||
            Session != "paste" + nonce.ToString("N") || (expected != null && Session != expected))
            throw new InvalidDataException();
    }

    // Independent of the mapping: a failed OpenExisting must be observable too.
    // Only fixed-width numbers cross this channel, never terminal data or exception messages.
    enum Step { SessionId, OpenMap, MapView, InputHandle, OutputHandle, InputMode,
                OutputMode, CodePage, SetInput, SetOutput, EnablePaste, Ready,
                ReadRecords, ReadWide, Publish, PrivateConsole, StdInputConsole,
                StdInputRedirected, StdOutputConsole, StdOutputRedirected, DeviceModes }
    static Step step;
    static string StatusPath(bool control)
    {
        return Path.Combine(Root, control ? "control.status" : "pane.status");
    }

    static void RecordStatus(bool control, Exception error)
    {
        using (var file = new FileStream(StatusPath(control), FileMode.Append, FileAccess.Write, FileShare.Read))
        using (var record = new BinaryWriter(file))
        using (var process = Process.GetCurrentProcess())
        {
            var native = error as Win32Exception;
            uint sid;
            if (!ProcessIdToSessionId(process.Id, out sid)) sid = uint.MaxValue;
            record.Write(process.Id);
            record.Write(sid);
            record.Write((int)step);
            record.Write(error == null ? 0 : error.HResult);
            record.Write(native == null ? 0 : native.NativeErrorCode);
        }
    }

    static bool StandardIsConsole(int id)
    {
        IntPtr h = GetStdHandle(id);
        int mode;
        return h != Zero && h != new IntPtr(-1) && GetConsoleMode(h, out mode);
    }

    // Open only the console already attached to this process. Never attach to
    // a parent or allocate another console if ConPTY setup failed.
    static IntPtr OpenDevice(string name)
    {
        const uint readWrite = 0xC0000000, shareReadWrite = 3, openExisting = 3;
        IntPtr h = CreateFileW(name, readWrite, shareReadWrite, Zero, openExisting, 0, Zero);
        Check(h != new IntPtr(-1));
        return h;
    }

    // No raw input or screen contents go to disk. One writer publishes a
    // monotonically increasing length after appending each batch.
    static string MapName(bool control) { return @"Local\" + Session + (control ? "-control" : "-pane"); }
    static void Receive(bool control)
    {
        step = Step.SessionId;
        LoadSession(null);
        RecordStatus(control, null);
        step = Step.OpenMap;
        using (var map = MemoryMappedFile.OpenExisting(MapName(control), MemoryMappedFileRights.ReadWrite))
        {
            step = Step.MapView;
            using (var view = map.CreateViewAccessor(0, Capacity, MemoryMappedFileAccess.ReadWrite))
                ReadConsole(control, view);
        }
    }

    static void ReadConsole(bool control, MemoryMappedViewAccessor view)
    {
        step = Step.PrivateConsole;
        var ids = new int[2];
        uint count = GetConsoleProcessList(ids, (uint)ids.Length);
        Check(count != 0);
        using (var self = Process.GetCurrentProcess())
            if (count != 1 || ids[0] != self.Id) throw new InvalidOperationException();
        step = StandardIsConsole(-10) ? Step.StdInputConsole : Step.StdInputRedirected;
        RecordStatus(control, null);
        step = StandardIsConsole(-11) ? Step.StdOutputConsole : Step.StdOutputRedirected;
        RecordStatus(control, null);

        IntPtr input = Zero, output = Zero;
        try
        {
            step = Step.InputHandle;
            input = OpenDevice("CONIN$");
            step = Step.OutputHandle;
            output = OpenDevice("CONOUT$");
            ReadDevices(control, view, input, output);
        }
        finally { Close(ref output); Close(ref input); }
    }

    static void ReadDevices(bool control, MemoryMappedViewAccessor view, IntPtr input, IntPtr output)
    {
        int inputMode, outputMode;
        step = Step.InputMode;
        Check(GetConsoleMode(input, out inputMode));
        step = Step.OutputMode;
        Check(GetConsoleMode(output, out outputMode));
        step = Step.DeviceModes;
        RecordStatus(control, null);
        // Both readers publish UTF-16LE units without a console code-page conversion.
        step = Step.SetInput;
        Check(SetConsoleMode(input, (inputMode & ~7) | 0x200));
        step = Step.SetOutput;
        Check(SetConsoleMode(output, outputMode | 7));
        step = Step.EnablePaste;
        Send(output, "\x1b[?2004h" + (control ? "\x1b[?9001h" : ""));
        step = Step.Ready;
        RecordStatus(control, null);
        var records = new Record[64];
        byte[] data = new byte[4096];
        int total = 0;
        view.Write(0, 1);
        for (;;)
        {
            int n;
            if (control)
            {
                // Match Herdr's ReadConsoleInputW boundary. Compare the
                // key-down UTF-16 projection, not physical key identities.
                int count;
                step = Step.ReadRecords;
                Check(ReadConsoleInputW(input, records, records.Length, out count));
                n = 0;
                for (int i = 0; i < count; i++)
                {
                    Record r = records[i];
                    if (r.type != 1 || r.down == 0 || r.unicode == 0) continue;
                    for (int j = 0; j < r.repeat; j++)
                    {
                        data[n++] = (byte)r.unicode;
                        data[n++] = (byte)(r.unicode >> 8);
                    }
                }
            }
            else
            {
                step = Step.ReadWide;
                int units;
                Check(ReadConsoleW(input, data, data.Length / 2, out units, Zero));
                if (units == 0) throw new EndOfStreamException();
                n = checked(units * 2);
            }
            step = Step.Publish;
            if (total + n > Capacity - 8) throw new InvalidDataException();
            view.WriteArray(8 + total, data, 0, n);
            total += n;
            Thread.MemoryBarrier();
            view.Write(4, total);
        }
    }

    // Microsoft.Windows.Console.ConPTY 1.24.260710001 inc/conpty.h.
    // COORD is two adjacent 16-bit values passed by value.
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    delegate int CreatePty(int coord, IntPtr input, IntPtr output, int flags, out IntPtr console);
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    delegate void ClosePty(IntPtr console);
    static CreatePty createOuter = CreatePseudoConsole;
    static ClosePty closeOuter = ClosePseudoConsole;

    static void RequireLocalFile(string path)
    {
        if (path.Length < 3 || path[1] != ':' || path[2] != '\\' ||
            path.IndexOf(':', 2) >= 0 || Path.GetFullPath(path) != path ||
            new DriveInfo(Path.GetPathRoot(path)).DriveType != DriveType.Fixed)
            throw new InvalidDataException();
        for (string p = path; p != null; p = Path.GetDirectoryName(p))
            if ((File.GetAttributes(p) & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException();
        if ((File.GetAttributes(path) & FileAttributes.Directory) != 0)
            throw new InvalidDataException();
    }

    static void Verify(FileStream file, string digest)
    {
        using (var hash = SHA256.Create())
        {
            string actual = BitConverter.ToString(hash.ComputeHash(file)).Replace("-", "");
            if (!actual.Equals(digest, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException();
            Console.WriteLine("{0} sha256={1}", stage, actual);
        }
    }

    static IntPtr Export(IntPtr library, string name)
    {
        stage = "resolve-" + name;
        IntPtr address = GetProcAddress(library, name);
        Check(address != Zero);
        return address;
    }

    static int RunBackend(string exe, string backend)
    {
        stage = "outer-backend";
        if (backend == "system")
        {
            Console.WriteLine("outer_conpty=system");
            return Drive(exe);
        }
        if (backend != "bundled") throw new InvalidDataException();
        stage = "bundle-paths";
        RequireLocalFile(exe);
        string root = Path.Combine(Path.GetDirectoryName(exe), "conpty");
        string dll = Path.Combine(root, "conpty.dll");
        string host = Path.Combine(root, "x64", "OpenConsole.exe");
        RequireLocalFile(dll);
        RequireLocalFile(host);
        if (File.Exists(Path.Combine(root, "OpenConsole.exe"))) throw new InvalidDataException();

        // Pins from packaging/windows/conpty.json, bundles.x86_64. Keep both
        // files locked against replacement through both runs and both closes.
        using (var library = File.Open(dll, FileMode.Open, FileAccess.Read, FileShare.Read))
        using (var server = File.Open(host, FileMode.Open, FileAccess.Read, FileShare.Read))
        {
            stage = "bundle-dll";
            Verify(library, "39fba2713e2495117b1591ae8c32a3b904bea7aa66069cf7815e2844c76d75d8");
            stage = "bundle-openconsole-x64";
            Verify(server, "b7fd936c2668b87b9ecf7b3366dc6568afc1c6f981874cba3e955a1c35cf8160");
            stage = "bundle-load";
            IntPtr module = LoadLibraryExW(dll, Zero, 0x800); // dependencies from System32 only
            Check(module != Zero);
            try
            {
                var path = new StringBuilder(32768);
                Check(GetModuleFileNameW(module, path, path.Capacity) != 0);
                if (!dll.Equals(path.ToString(), StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException();
                createOuter = (CreatePty)Marshal.GetDelegateForFunctionPointer(
                    Export(module, "ConptyCreatePseudoConsole"), typeof(CreatePty));
                closeOuter = (ClosePty)Marshal.GetDelegateForFunctionPointer(
                    Export(module, "ConptyClosePseudoConsole"), typeof(ClosePty));
                Console.WriteLine("outer_conpty=bundled exports_verified=True");
                return Drive(exe);
            }
            finally { FreeLibrary(module); }
        }
    }

    sealed class Run : IDisposable
    {
        IntPtr job, server, foreground, console, writer, reader;
        Thread drain;
        MemoryMappedFile map;
        MemoryMappedViewAccessor view;
        bool control;
        long statusOffset;
        int controlPid;
        bool receiverReady;
        string Role { get { return control ? "control" : "pane"; } }

        // Only the short-lived driver changes its own standard handle slots.
        // Keep the SSH pipes open, but do not let their values become the
        // console client's startup handles. Restore before logging or resuming.
        static void CreateSuspended(string role, string exe, StringBuilder command,
                                    int flags, ref Startup si, ref Child child)
        {
            IntPtr[] saved = si.attributes == Zero ? new IntPtr[0] :
                new[] { GetStdHandle(-10), GetStdHandle(-11), GetStdHandle(-12) };
            int cleared = 0;
            try
            {
                stage = role + "-clear-driver-stdio";
                for (; cleared < saved.Length; cleared++)
                    Check(SetStdHandle(-10 - cleared, Zero));
                stage = role + "-CreateProcessW";
                Child created;
                Check(CreateProcessW(exe, command, Zero, Zero, false, flags, Zero, Root, ref si, out created));
                child = created;
            }
            finally
            {
                int error = 0;
                while (cleared > 0)
                {
                    cleared--;
                    if (!SetStdHandle(-10 - cleared, saved[cleared]))
                        error = Marshal.GetLastWin32Error();
                }
                if (error != 0)
                {
                    stage = role + "-restore-driver-stdio";
                    throw new Win32Exception(error);
                }
            }
        }

        IntPtr Start(string exe, string args, IntPtr pty)
        {
            string role = pty == Zero ? "server" : control ? "control" : "client";
            Startup si = new Startup();
            si.size = Marshal.SizeOf(si);
            bool initialized = false;
            int flags = 4; // CREATE_SUSPENDED: acquire ownership before any code runs
            try
            {
                if (pty == Zero)
                {
                    si.size -= IntPtr.Size;
                    flags |= 0x08000000; // CREATE_NO_WINDOW
                }
                else
                {
                    // EXTENDED_STARTUPINFO_PRESENT. Leave STARTF_USESTDHANDLES
                    // unset: the pseudoconsole supplies all three handles.
                    flags |= 0x80000;
                    IntPtr size = Zero;
                    stage = role + "-attribute-size";
                    InitializeProcThreadAttributeList(Zero, 1, 0, ref size);
                    Check(size != Zero);
                    si.attributes = Marshal.AllocHGlobal(size);
                    stage = role + "-attribute-init";
                    Check(InitializeProcThreadAttributeList(si.attributes, 1, 0, ref size));
                    initialized = true;
                    stage = role + "-attribute-pty";
                    Check(UpdateProcThreadAttribute(si.attributes, 0, (IntPtr)0x20016, pty, (IntPtr)IntPtr.Size, Zero, Zero));
                }
                Child child = new Child();
                var command = new StringBuilder("\"" + exe + "\" " + args);
                try
                {
                    CreateSuspended(role, exe, command, flags, ref si, ref child);
                    stage = role + "-assign-job";
                    Check(AssignProcessToJobObject(job, child.process));
                    stage = role + "-session-id";
                    uint sid;
                    Check(ProcessIdToSessionId(child.pid, out sid));
                    Console.WriteLine("created={0} pid={1} windows_session={2}", role, child.pid, sid);
                    if (sid != driverSession) throw new InvalidDataException();
                    if (control) controlPid = child.pid;
                    stage = role + "-resume";
                    Check(ResumeThread(child.thread) != uint.MaxValue);
                    return child.process;
                }
                catch
                {
                    if (child.process != Zero) TerminateProcess(child.process, 1);
                    Close(ref child.process);
                    throw;
                }
                finally { Close(ref child.thread); }
            }
            finally
            {
                if (initialized) DeleteProcThreadAttributeList(si.attributes);
                Marshal.FreeHGlobal(si.attributes);
            }
        }

        void Attach(string exe, string args)
        {
            IntPtr input = Zero, output = Zero;
            string role = control ? "control" : "client";
            try
            {
                stage = role + "-input-pipe";
                Check(CreatePipe(out input, out writer, Zero, 0));
                stage = role + "-output-pipe";
                Check(CreatePipe(out reader, out output, Zero, 0));
                stage = role + "-CreatePseudoConsole";
                Marshal.ThrowExceptionForHR(createOuter(120 | (32 << 16), input, output, 0, out console));
                // Drain before launch and throughout synchronous ClosePseudoConsole.
                drain = new Thread(delegate() {
                    byte[] buf = new byte[8192];
                    int n;
                    while (ReadFile(reader, buf, buf.Length, out n, Zero) && n > 0) {}
                });
                drain.IsBackground = true;
                drain.Start();
                foreground = Start(exe, args, console);
            }
            finally { Close(ref input); Close(ref output); }
        }

        bool ReceiverFailed()
        {
            string path = StatusPath(control);
            if (!File.Exists(path)) return false;
            using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
            using (var record = new BinaryReader(file))
            {
                file.Position = statusOffset;
                while (file.Length - file.Position >= 20)
                {
                    int pid = record.ReadInt32(), sid = record.ReadInt32();
                    Step reported = (Step)record.ReadInt32();
                    int hr = record.ReadInt32(), win32 = record.ReadInt32();
                    statusOffset = file.Position;
                    Console.WriteLine("receiver={0} pid={1} windows_session={2} step={3} hr=0x{4:X8} win32={5}",
                        Role, pid, sid, reported, hr, win32);
                    if (hr != 0 || sid != driverSession || (control && pid != controlPid))
                    {
                        stage = Role + "-receiver-" + reported;
                        return true;
                    }
                    if (reported == Step.Ready) receiverReady = true;
                }
            }
            return false;
        }

        void CheckChild(IntPtr process, string role)
        {
            if (process == Zero) return;
            uint wait = WaitForSingleObject(process, 0);
            if (wait == 258) return;
            int error = Marshal.GetLastWin32Error();
            Console.WriteLine("during={0} child={1} wait={2}", stage, role, wait);
            stage = role + "-wait";
            if (wait == uint.MaxValue) throw new Win32Exception(error);
            stage = role + "-GetExitCodeProcess";
            uint code;
            Check(GetExitCodeProcess(process, out code));
            Console.WriteLine("child={0} exit={1} hex=0x{1:X8}", role, code);
            stage = role + "-exit";
            if (role == "control" && (code / 100 == 1 || code / 100 == 2) &&
                code % 100 <= (uint)Step.DeviceModes)
                stage = "control-receiver-" + (Step)(code % 100);
            ReceiverFailed();
            throw new InvalidOperationException();
        }

        void Alive()
        {
            CheckChild(server, "server");
            CheckChild(foreground, control ? "control" : "client");
            if (ReceiverFailed())
            {
                if (control)
                {
                    WaitForSingleObject(foreground, 1000);
                    CheckChild(foreground, "control");
                }
                throw new InvalidDataException();
            }
        }

        public void Open(string exe, bool direct)
        {
            control = direct;
            stage = Role + "-create-map";
            map = MemoryMappedFile.CreateNew(MapName(control), Capacity);
            stage = Role + "-map-view";
            view = map.CreateViewAccessor(0, Capacity, MemoryMappedFileAccess.ReadWrite);
            stage = Role + "-create-job";
            job = CreateJobObjectW(Zero, Zero);
            Check(job != Zero);
            // x64 JOBOBJECT_EXTENDED_LIMIT_INFORMATION, BasicLimitInformation.LimitFlags
            byte[] limits = new byte[144];
            BitConverter.GetBytes(0x2000).CopyTo(limits, 16); // KILL_ON_JOB_CLOSE
            stage = Role + "-job-limits";
            Check(SetInformationJobObject(job, 9, limits, limits.Length));
            string prefix = "--session " + Session + " ";
            if (direct) Attach(Self, "control");
            else
            {
                // Explicit server/client avoids the Windows auto-launch WMI path
                // which could start a daemon outside our job.
                server = Start(exe, prefix + "server", Zero);
            }
            var clock = Stopwatch.StartNew();
            string marker = Path.Combine(Root, "home", "run", "sessions", Session, "herdr-client.sock");
            while (!receiverReady || view.ReadInt32(0) != 1 || (!direct && !File.Exists(marker)))
            {
                stage = !receiverReady ? Role + "-wait-receiver" :
                    view.ReadInt32(0) != 1 ? Role + "-wait-map" : "server-wait-socket";
                Alive();
                if (clock.ElapsedMilliseconds > 20000) throw new TimeoutException();
                Thread.Sleep(25);
            }
            if (!direct)
            {
                stage = "client-start";
                Attach(exe, prefix + "client");
                stage = "client-wait-reader";
                clock.Restart();
                while (!File.Exists(Trace) || !File.ReadAllText(Trace).Contains("reader=windows-console"))
                {
                    Alive();
                    if (clock.ElapsedMilliseconds > 15000) throw new TimeoutException();
                    Thread.Sleep(50);
                }
                Thread.Sleep(500);
            }
            else Thread.Sleep(150);
            Alive();
        }

        public string Exchange(string input, string expected)
        {
            Alive();
            int target = checked(expected.Length * 2);
            Send(writer, input);
            var clock = Stopwatch.StartNew();
            long lastChange = 0;
            int size = -1;
            while (clock.ElapsedMilliseconds < 5000)
            {
                Alive();
                int n = view.ReadInt32(4);
                if (n != size) { size = n; lastChange = clock.ElapsedMilliseconds; }
                if (size >= target && clock.ElapsedMilliseconds - lastChange >= 500) break;
                Thread.Sleep(20);
            }
            if (size < 0 || clock.ElapsedMilliseconds - lastChange < 500) throw new TimeoutException();
            byte[] data = new byte[size];
            view.ReadArray(8, data, 0, size);
            // Keep even isolated surrogate units visible to the diagnostics.
            if ((size & 1) != 0) throw new InvalidDataException();
            char[] units = new char[size / 2];
            Buffer.BlockCopy(data, 0, units, 0, size);
            return new string(units);
        }

        public void Dispose()
        {
            Close(ref job);
            Close(ref writer);
            if (console != Zero) closeOuter(console);
            bool done = drain == null || drain.Join(3000);
            Close(ref reader);
            if (foreground != Zero) done &= WaitForSingleObject(foreground, 5000) == 0;
            if (server != Zero) done &= WaitForSingleObject(server, 5000) == 0;
            Close(ref foreground);
            Close(ref server);
            if (view != null) view.Dispose();
            if (map != null) map.Dispose();
            if (!done) { stage = "cleanup"; throw new TimeoutException(); }
        }
    }

    static void Configure()
    {
        foreach (string key in Environment.GetEnvironmentVariables().Keys)
            if (key.StartsWith("HERDR_", StringComparison.OrdinalIgnoreCase) ||
                key.StartsWith("SSH_", StringComparison.OrdinalIgnoreCase))
                Environment.SetEnvironmentVariable(key, null);
        foreach (string key in new[] { "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA",
                                        "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME" })
            Environment.SetEnvironmentVariable(key, Root);
        Environment.SetEnvironmentVariable("HERDR_HOME", Path.Combine(Root, "home"));
        Environment.SetEnvironmentVariable("HERDR_SESSION", Session);
        Environment.SetEnvironmentVariable("HERDR_STARTUP_CWD", Root);
        Environment.SetEnvironmentVariable("HERDR_WINDOWS_INPUT_TRACE_FILE", Trace);
        string config = Path.Combine(Root, "test.toml");
        File.WriteAllText(config, "onboarding = false\n[update]\nversion_check = false\nmanifest_check = false\n" +
            "[terminal]\ndefault_shell = \"" + Self.Replace("\\", "\\\\") + "\"\n");
        Environment.SetEnvironmentVariable("HERDR_CONFIG_PATH", config);
    }

    static string Logical(string text) { return text.Replace("\r\n", "\n").Replace('\r', '\n'); }

    static void Components(string label, string frame, string expected)
    {
        int invalid = 0, replacements = 0, questions = 0;
        for (int i = 0; i < frame.Length; i++)
        {
            if (char.IsSurrogatePair(frame, i)) { i++; continue; }
            if (char.IsSurrogate(frame[i])) invalid++;
            if (frame[i] == '\ufffd') replacements++;
            if (frame[i] == '?') questions++;
        }
        string logical = Logical(frame);
        string[] lines = logical.Split('\n');
        Console.WriteLine("{0} utf16_units={1} expected_units={2} utf8_length_match={3} chinese={4} emoji={5} blank_line={6} replacements={7} question_marks={8} invalid_surrogates={9}",
            label, frame.Length, expected.Length,
            invalid == 0 && Encoding.UTF8.GetByteCount(frame) == Encoding.UTF8.GetByteCount(expected),
            lines[0] == Begin + "# \u4e2d\u6587", lines.Length > 2 && lines[2] == "- \U0001F600",
            lines.Length == 4 && lines[1].Length == 0, replacements, questions, invalid);
    }

    // CSI Vk;Sc;Uc;Kd;Cs;Rc_ . Parse exactly one layer of the control
    // observation. Never search for a valid subsequence in an invalid stream.
    struct Key
    {
        public ushort vk, scan, unit;
        public uint state;
        public bool down;

        public static bool Parse(string report, out Key key)
        {
            key = new Key();
            if (!report.StartsWith("\x1b[", StringComparison.Ordinal)) return false;
            string[] f = report.Substring(2).Split(';');
            if (f.Length != 6 || (f[3] != "0" && f[3] != "1") || f[5] != "1") return false;
            foreach (string field in f)
                foreach (char c in field)
                    if (c < '0' || c > '9') return false;
            key.down = f[3] == "1";
            var culture = CultureInfo.InvariantCulture;
            return ushort.TryParse(f[0], NumberStyles.None, culture, out key.vk) &&
                   ushort.TryParse(f[1], NumberStyles.None, culture, out key.scan) &&
                   ushort.TryParse(f[2], NumberStyles.None, culture, out key.unit) &&
                   uint.TryParse(f[4], NumberStyles.None, culture, out key.state);
        }
    }

    const string Emoji = "\U0001F600";

    static bool InspectHost(string label, string raw, string plain, string mixed, out bool missingOnlyEmoji)
    {
        missingOnlyEmoji = false;
        string[] reports = raw.Split('_');
        int count = reports.Length - 1;
        bool syntax = count > 0 && reports[count].Length == 0;
        var projection = new StringBuilder();
        Key press = new Key();
        int pairs = 0, modifiers = 0, errors = 0, unpaired = 0;
        int unicodeDownOnly = 0;
        Key modifier = new Key();
        uint held = 0;
        for (int i = 0; i < count && syntax; i++)
        {
            Key k;
            if (!Key.Parse(reports[i], out k)) { syntax = false; break; }
            if (press.down)
            {
                if (!k.down && k.vk == press.vk && k.scan == press.scan &&
                    k.unit == press.unit && k.state == press.state)
                {
                    pairs++;
                    press = new Key();
                    continue;
                }
                // Report standalone Unicode packets separately. Do not count
                // them as matching releases or invent the missing key-up.
                if (press.unit >= 128 && press.scan == 0 && press.state == 0 &&
                    (press.vk == 0 || press.vk == 231)) unicodeDownOnly++;
                unpaired++;
                press = new Key();
            }
            if (k.unit == 0)
            {
                // The synthetic fixture needs only Shift and left Ctrl.
                uint bit = k.vk == 16 || k.vk == 160 || k.vk == 161 ? 16u :
                           k.vk == 17 || k.vk == 162 ? 8u : 0u;
                if (bit == 0 || (bit == 8 && k.scan != 29) ||
                    (k.down ? held != 0 : modifier.vk != k.vk || modifier.scan != k.scan)) errors++;
                modifier = k.down ? k : new Key();
                held = k.down ? held | bit : held & ~bit;
                if (k.state != held) errors++;
                modifiers++;
                continue;
            }
            if (!k.down) { errors++; continue; }
            if (k.state != held || (k.unit == 10 && (k.vk != 13 || k.scan != 28 || held != 8))) errors++;
            projection.Append((char)k.unit);
            press = k;
        }
        if (press.down) unpaired++;
        if (held != 0) errors++;
        string decoded = projection.ToString();
        bool valid = syntax && errors == 0 && unpaired == 0;
        Console.WriteLine("{0} full_syntax={1} key_records={2} pairs={3} modifiers={4} unpaired={5} key_errors={6} keys_valid={7} unicode_down_only={8}",
            label, syntax, count, pairs, modifiers, unpaired, errors, valid, unicodeDownOnly);
        if (!syntax)
        {
            Console.WriteLine("{0} projected_emoji_missing=unknown", label);
            return false;
        }
        Summary(label + "_keydown", decoded);
        Components(label + "_keydown", decoded, plain);
        // Projection is diagnostic even if the key-pair structure failed.
        // Never delete anything from observed data to manufacture a match.
        missingOnlyEmoji = decoded == plain.Replace(Emoji, "");
        Console.WriteLine("{0} projected_emoji_missing={1} projection_missing_only_emoji={2}",
            label, !decoded.Contains(Emoji), missingOnlyEmoji);
        bool exactLf = raw.Length - raw.Replace(Report, "").Length == 3 * Report.Length;
        bool projected = errors == 0 && unpaired == unicodeDownOnly && decoded == plain && exactLf;
        Console.WriteLine("{0} keydown_equals_plain={1} keydown_equals_mixed={2} unicode_projection_match={3} validated_plain={4}",
            label, decoded == plain, decoded == mixed, projected, valid && projected);
        return valid && projected;
    }

    static void Summary(string label, string text)
    {
        Console.WriteLine("{0} bytes={1} cr={2} lf={3} esc={4} reports={5}", label,
            Encoding.UTF8.GetByteCount(text), text.Split('\r').Length - 1,
            text.Split('\n').Length - 1, text.Split('\x1b').Length - 1,
            (text.Length - text.Replace(Report, "").Length) / Report.Length);
    }

    static int Drive(string exe)
    {
        stage = "configure";
        Configure();
        string body = "# \u4e2d\u6587\n\n- " + Emoji + "\nend";
        string plain = Begin + body + End;
        string mixed = Begin + body.Replace("\n", Report) + End;
        Summary("sent_plain", plain);
        Summary("sent_mixed", mixed);
        bool preserved, plainMissing, mixedMissing;
        string windows = plain.Replace("\n", "\r\n");
        using (var direct = new Run())
        {
            direct.Open(exe, true);
            stage = "control-read";
            string first = direct.Exchange(plain, plain);
            Summary("host_plain", first);
            string all = direct.Exchange(mixed, first + mixed);
            string last = all.Substring(first.Length);
            Summary("host_mixed", last);
            preserved = last == mixed;
            Console.WriteLine("control_plain_unchanged={0} control_mixed_unchanged={1}", first == plain, preserved);
            bool plainKeys = InspectHost("host_plain", first, plain, mixed, out plainMissing);
            bool mixedKeys = InspectHost("host_mixed", last, plain, mixed, out mixedMissing);
            Console.WriteLine("host_streams_identical={0} both_validate_as_plain={1} mixed_raw_coverage={2}",
                first == last, plainKeys && mixedKeys, preserved ? "observed_in_control" : "not_preserved");
        }

        using (var tui = new Run())
        {
            tui.Open(exe, false);
            stage = "focus";
            // Positive, non-submitting round trip through the actual TUI.
            string seen = tui.Exchange("q", "q");
            if (seen != "q") throw new InvalidDataException();
            bool passed = true;
            bool onlyFrames = true;
            bool remainder = true;
            foreach (string payload in new[] { plain, mixed })
            {
                stage = payload == plain ? "pane-plain" : "pane-mixed";
                string received = tui.Exchange(payload, seen + plain);
                string frame = received.Substring(seen.Length);
                Summary(stage, frame);
                Components(stage, frame, windows);
                bool wrapped = frame.StartsWith(Begin, StringComparison.Ordinal) &&
                    frame.IndexOf(Begin, Begin.Length, StringComparison.Ordinal) < 0 &&
                    frame.IndexOf(End, StringComparison.Ordinal) == frame.Length - End.Length &&
                    frame.Length >= Begin.Length + End.Length;
                bool exact = Logical(frame) == plain;
                Console.WriteLine("frame_only={0} logical_match={1} windows_crlf_match={2}",
                    wrapped, exact, frame == windows);
                bool eligible = payload == plain ? plainMissing : mixedMissing;
                bool restExact = eligible && wrapped && frame == windows.Replace(Emoji, "");
                Console.WriteLine("{0} diagnostic_without_host_emoji_exact={1}",
                    stage, eligible ? restExact.ToString() : "not_applicable");
                remainder &= restExact;
                onlyFrames &= wrapped;
                passed &= wrapped && exact && frame == windows;
                seen = received;
            }
            Console.WriteLine("only_frames_before_enter={0} no_early_submit={1}",
                onlyFrames, passed ? "verified" : "unverified");
            stage = "submit";
            string after = tui.Exchange("\r", seen + "\r");
            string suffix = after.Substring(seen.Length);
            Summary("explicit_enter", suffix);
            bool submit = suffix == "\r" || suffix == "\n";
            string trace = File.ReadAllText(Trace);
            Console.WriteLine("single_enter={0} serialized_record_observed={1}", submit,
                trace.Contains("transport=win32-serialized"));
            Console.WriteLine("single_cr={0} diagnostic_both_remainders_and_enter_exact={1}",
                suffix == "\r", plainMissing && mixedMissing
                    ? (remainder && suffix == "\r").ToString() : "not_applicable");
            Console.WriteLine("terminal_exact={0} terminal_pass={1} mixed_raw_preserved_in_control={2}",
                passed, passed && submit, preserved);
            if (!passed || !submit) return 1;
        }
        // Even a correct pane cannot qualify the mixed replay if the parallel
        // host control rewrote the sequence before the application boundary.
        return preserved ? 0 : 2;
    }

    static uint driverSession;
    static int Main(string[] args)
    {
        bool driver = args.Length == 4 && args[0] == "drive";
        bool control = args.Length == 1 && args[0] == "control";
        try
        {
            if (!driver) { Receive(control); return 1; }
            stage = "driver-session";
            LoadSession(args[2]);
            using (var process = Process.GetCurrentProcess())
            {
                Check(ProcessIdToSessionId(process.Id, out driverSession));
                Console.WriteLine("driver_pid={0} windows_session={1} session={2}", process.Id, driverSession, Session);
            }
            stage = "configure";
            // A stuck synchronous console API must not strand the SSH runner.
            using (var timer = new Timer(delegate(object state) {
                Console.WriteLine("failed_stage={0} watchdog_ms=90000", stage);
                Environment.Exit(1);
            }, null, 90000, Timeout.Infinite))
                return RunBackend(args[1], args[3]);
        }
        catch (Exception error)
        {
            if (!driver)
            {
                try { RecordStatus(control, error); }
                catch { return 200 + (int)step; }
                return 100 + (int)step;
            }
            else
            {
                var native = error as Win32Exception;
                Console.WriteLine("failed_stage={0} type={1} code={2}", stage, error.GetType().Name,
                    native == null ? error.HResult : native.NativeErrorCode);
            }
            return 1;
        }
    }
}
