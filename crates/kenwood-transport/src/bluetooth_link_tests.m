// Included after the selected-device pipeline: devices that are not connected
// yet, and links that end while the pipeline waits. These NSObject fixtures
// never enumerate devices or invoke an IOBluetooth implementation.
//
// They do what macOS 27 does. A query connects a device that is not connected
// and never calls its target. macOS gives a device up after a while without a
// report, and ignores each query until then. On a connected device, a query
// calls its target at once. When a link ends before the channel is open, only
// `isConnected` changes, and closing the channel is not confirmed.
typedef enum {
    LINK_LASTS,
    LINK_ENDS_IN_QUERY,
    LINK_ENDS_IN_OPENING,
    CHANNEL_CLOSES_IN_OPENING,
    LINK_ENDS_IN_CLOSING,
} LinkEvent;

typedef struct {
    BOOL serial_port;       // Otherwise the fixed channel 27.
    BOOL connected;         // Before the opening begins.
    double answers_after;   // Seconds after the beginning. Below 0: never.
    LinkEvent event;
    int failure;            // 0 if the opening has to succeed.
    unsigned connects;      // Queries without a target that are not ignored.
    unsigned queries;       // Queries with a target.
    unsigned opens;
    double ends_by;         // Latest end in seconds after the beginning.
} LinkCase;

typedef struct {
    LinkCase expected;
    double now;
    double gives_up_at;     // Until then, macOS tries to connect the device.
    double ends_at;         // Below 0: no change is due.
    BOOL connected;
    unsigned asks;          // Queries without a target, ignored ones included.
    unsigned connects;
    unsigned queries;
    unsigned opens;
    unsigned closes;
    __weak id channel;
    __weak id delegate;
} LinkFixture;

static const double kLinkDeadline = 20.0;
static const double kGivesUpAfter = 16.0;
static LinkFixture g_link_fixture;

static double link_fixture_now(void) { return g_link_fixture.now; }

static SInt32 link_fixture_pump(double seconds) {
    LinkFixture *fixture = &g_link_fixture;
    fixture->now += seconds;
    double answers_after = fixture->expected.answers_after;
    if (fixture->now < fixture->gives_up_at && answers_after >= 0.0 &&
        fixture->now >= answers_after) {
        fixture->gives_up_at = 0.0;
        fixture->connected = YES;
    }
    if (fixture->ends_at >= 0.0 && fixture->now >= fixture->ends_at) {
        fixture->ends_at = -1.0;
        if (fixture->expected.event == CHANNEL_CLOSES_IN_OPENING) {
            [fixture->delegate rfcommChannelClosed:fixture->channel];
        } else {
            fixture->connected = NO;
        }
    }
    return kCFRunLoopRunTimedOut;
}

@interface LinkTestChannel : NSObject {
    __weak id _delegate;
}
- (IOReturn)setDelegate:(id)delegate;
- (IOReturn)closeChannel;
- (BluetoothRFCOMMChannelID)getChannelID;
@end

@implementation LinkTestChannel
- (IOReturn)setDelegate:(id)delegate {
    _delegate = delegate;
    return kIOReturnSuccess;
}
- (IOReturn)closeChannel {
    LinkFixture *fixture = &g_link_fixture;
    fixture->closes++;
    if (fixture->expected.event == LINK_ENDS_IN_CLOSING) {
        fixture->ends_at = fixture->now + 0.2;
    } else if (fixture->connected) {
        [_delegate rfcommChannelClosed:(IOBluetoothRFCOMMChannel *)self];
    }
    return kIOReturnSuccess;
}
- (BluetoothRFCOMMChannelID)getChannelID { return 27; }
@end

@interface LinkTestRecord : NSObject
- (BOOL)matchesUUID16:(BluetoothSDPUUID16)uuid;
- (IOReturn)getRFCOMMChannelID:(BluetoothRFCOMMChannelID *)channel_id;
@end

@implementation LinkTestRecord
- (BOOL)matchesUUID16:(BluetoothSDPUUID16)uuid { return uuid == 0x1101; }
- (IOReturn)getRFCOMMChannelID:(BluetoothRFCOMMChannelID *)channel_id {
    *channel_id = 27;
    return kIOReturnSuccess;
}
@end

@interface LinkTestDevice : NSObject
- (BOOL)isConnected;
- (NSString *)addressString;
- (NSArray *)services;
- (IOReturn)performSDPQuery:(id)target;
- (IOReturn)openRFCOMMChannelAsync:(IOBluetoothRFCOMMChannel **)channel
                   withChannelID:(BluetoothRFCOMMChannelID)channel_id
                        delegate:(id)delegate;
@end

@implementation LinkTestDevice
- (BOOL)isConnected { return g_link_fixture.connected; }
- (NSString *)addressString { return @"00-11-22-33-44-55"; }
- (NSArray *)services { return @[[[LinkTestRecord alloc] init]]; }
- (IOReturn)performSDPQuery:(id)target {
    LinkFixture *fixture = &g_link_fixture;
    if (!target) fixture->asks++;
    if (fixture->now < fixture->gives_up_at) return kIOReturnSuccess;
    if (target) fixture->queries++; else fixture->connects++;
    if (!fixture->connected) {
        fixture->gives_up_at = fixture->now + kGivesUpAfter;
        return kIOReturnSuccess;
    }
    if (target && fixture->expected.event == LINK_ENDS_IN_QUERY) {
        fixture->ends_at = fixture->now + 0.2;
        return kIOReturnSuccess;
    }
    [target sdpQueryComplete:(IOBluetoothDevice *)self status:kIOReturnSuccess];
    return kIOReturnSuccess;
}
- (IOReturn)openRFCOMMChannelAsync:(IOBluetoothRFCOMMChannel **)channel
                   withChannelID:(BluetoothRFCOMMChannelID)channel_id
                        delegate:(id)delegate {
    LinkFixture *fixture = &g_link_fixture;
    if (channel_id != 27 || !fixture->connected) return kIOReturnBadArgument;
    fixture->opens++;
    LinkTestChannel *created = [[LinkTestChannel alloc] init];
    [created setDelegate:delegate];
    *channel = (IOBluetoothRFCOMMChannel *)created;
    fixture->channel = created;
    fixture->delegate = delegate;
    if (fixture->expected.event == LINK_ENDS_IN_OPENING ||
        fixture->expected.event == CHANNEL_CLOSES_IN_OPENING) {
        fixture->ends_at = fixture->now + 0.2;
        return kIOReturnSuccess;
    }
    [delegate rfcommChannelOpenComplete:*channel status:kIOReturnSuccess];
    return kIOReturnSuccess;
}
@end

static BOOL link_case_is_right(LinkCase expected) {
    g_link_fixture = (LinkFixture){
        .expected = expected,
        .ends_at = -1.0,
        .connected = expected.connected,
    };
    const NativeOpenRuntime runtime = {
        .now = link_fixture_now,
        .pump = link_fixture_pump,
    };
    BOOL opened = NO;
    BOOL retired = YES;
    int failure = 0;
    double ended = 0.0;
    @autoreleasepool {
        LinkTestDevice *device = [[LinkTestDevice alloc] init];
        RfcommContext *ctx = open_selected_device(
            (IOBluetoothDevice *)device, expected.serial_port ? 0 : 27,
            expected.serial_port, &failure, kLinkDeadline, &runtime
        );
        ended = g_link_fixture.now;
        opened = ctx != NULL;
        if (ctx) retired = destroy_rfcomm_context_with_pump(ctx, link_fixture_pump);
    }
    const LinkFixture *fixture = &g_link_fixture;
    // The pipeline closes each channel once, unless it has ended already.
    BOOL has_ended = expected.event == CHANNEL_CLOSES_IN_OPENING ||
        expected.event == LINK_ENDS_IN_OPENING;
    unsigned closes = has_ended ? 0 : expected.opens;
    return opened == (expected.failure == 0) && failure == expected.failure &&
        retired && !g_unconfirmed_close && ended <= expected.ends_by &&
        fixture->asks <= 1.0 + ended &&
        fixture->connects == expected.connects &&
        fixture->queries == expected.queries &&
        fixture->opens == expected.opens && fixture->closes == closes;
}

// The complete failure path of a device that does not answer.
static int test_unreachable_device(void) {
    const LinkCase unreachable = {
        YES, NO, -1.0, LINK_LASTS, BT_HELPER_EXIT_CONNECT_DEADLINE, 2, 0, 0, 20.1,
    };
    if (!link_case_is_right(unreachable)) return 140;
    return report_failed_open(BT_HELPER_EXIT_CONNECT_DEADLINE);
}

static int test_link_changes(void) {
    static const LinkCase cases[] = {
        // A connected device is asked for its services at once.
        {YES, YES, -1.0, LINK_LASTS, 0, 0, 1, 1, 0.1},
        // Any other device is connected first and asked only then.
        {YES, NO, 3.0, LINK_LASTS, 0, 1, 1, 1, 3.2},
        {NO, NO, 3.0, LINK_LASTS, 0, 1, 0, 1, 3.2},
        // One that answers only after macOS has given it up is connected, too.
        {YES, NO, 18.0, LINK_LASTS, 0, 2, 1, 1, 18.2},
        // A device that does not answer takes all the time there is.
        {YES, NO, -1.0, LINK_LASTS, BT_HELPER_EXIT_CONNECT_DEADLINE, 2, 0, 0, 20.1},
        {NO, NO, -1.0, LINK_LASTS, BT_HELPER_EXIT_CONNECT_DEADLINE, 2, 0, 0, 20.1},
        // The end of a link or of the channel ends the opening at once.
        {YES, YES, -1.0, LINK_ENDS_IN_QUERY, BT_HELPER_EXIT_SDP_COMPLETION, 0, 1, 0, 0.4},
        {YES, YES, -1.0, LINK_ENDS_IN_OPENING, BT_HELPER_EXIT_RFCOMM_COMPLETION, 0, 1, 1, 0.4},
        {NO, YES, -1.0, LINK_ENDS_IN_OPENING, BT_HELPER_EXIT_RFCOMM_COMPLETION, 1, 0, 1, 0.4},
        {YES, YES, -1.0, CHANNEL_CLOSES_IN_OPENING, BT_HELPER_EXIT_RFCOMM_COMPLETION, 0, 1, 1, 0.4},
        // One that ends while an open channel is being closed has closed it.
        {YES, YES, -1.0, LINK_ENDS_IN_CLOSING, 0, 0, 1, 1, 0.1},
    };
    // The exit code names the first case that is wrong.
    for (size_t index = 0; index < sizeof(cases) / sizeof(cases[0]); index++) {
        if (!link_case_is_right(cases[index])) return 130 + (int)index;
    }
    return 0;
}
