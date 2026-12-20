#import <AppKit/AppKit.h>
extern char *link_desk_send(const char *,const char *);
extern void link_desk_free(char *);
static NSString *pretty(id v){
    if(!v)return @"";
    if([v isKindOfClass:NSString.class])return v;
    NSData *data=[NSJSONSerialization dataWithJSONObject:v options:NSJSONWritingPrettyPrinted|NSJSONWritingSortedKeys|NSJSONWritingFragmentsAllowed error:nil];
    return data?[[NSString alloc]initWithData:data encoding:NSUTF8StringEncoding]:@"";
}
static id request(NSString *path,id body){
    char *text=link_desk_send(path.UTF8String,body?pretty(body).UTF8String:NULL);
    if(!text)return nil;
    id obj=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:text length:strlen(text)] options:0 error:nil];
    link_desk_free(text);
    return obj;
}
@interface Desk:NSObject<NSWindowDelegate>
@property NSWindow *window;
@property NSSegmentedControl *tabs;
@property NSPopUpButton *target,*account,*slot,*version,*scope;
@property NSTextField *status,*heading;
@property NSTextView *entry,*output;
@property NSScrollView *editor,*viewer;
@property NSMutableArray<NSButton*> *buttons;
@property NSDictionary *state;
@property NSArray *rows;
@property NSString *selectedPath;
@property BOOL busy;
@property NSString *confirm;
#ifdef LINK_JOURNEY
@property NSString *testRoot;
@property NSString *ticket;
#endif
@end
@implementation Desk
- (NSTextView *)text:(NSScrollView *)box editable:(BOOL)editable{
    box.hasVerticalScroller=YES;box.borderType=NSBezelBorder;
    NSTextView *text=[[NSTextView alloc]initWithFrame:box.contentView.bounds];
    text.richText=NO;text.editable=editable;text.selectable=YES;
    text.automaticQuoteSubstitutionEnabled=NO;text.automaticDashSubstitutionEnabled=NO;
    text.font=[NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular];
    text.textContainerInset=NSMakeSize(10,8);
    text.autoresizingMask=NSViewWidthSizable;box.documentView=text;
    [self.window.contentView addSubview:box];return text;
}
- (NSPopUpButton *)menu:(NSRect)r{
    NSPopUpButton *v=[[NSPopUpButton alloc]initWithFrame:r pullsDown:NO];[self.window.contentView addSubview:v];return v;
}
- (instancetype)init{
    if(!(self=[super init]))return nil;
    self.window=[[NSWindow alloc]initWithContentRect:NSMakeRect(0,0,840,622) styleMask:NSWindowStyleMaskTitled|NSWindowStyleMaskClosable|NSWindowStyleMaskMiniaturizable backing:NSBackingStoreBuffered defer:NO];
    self.window.title=@"Link Workspace";self.window.releasedWhenClosed=NO;self.window.delegate=self;
    [self.window center];NSView *root=self.window.contentView;
    self.tabs=[NSSegmentedControl segmentedControlWithLabels:@[@"Approvals",@"Apps & accounts",@"Playground",@"Health & activity",@"Tool changes"] trackingMode:NSSegmentSwitchTrackingSelectOne target:self action:@selector(tab:)];
    self.tabs.frame=NSMakeRect(20,568,690,32);self.tabs.selectedSegment=0;
    [root addSubview:self.tabs];
    NSButton *reload=[NSButton buttonWithTitle:@"Reload" target:self action:@selector(load:)];
    reload.frame=NSMakeRect(720,568,98,32);[root addSubview:reload];
    self.heading=[NSTextField labelWithString:@""];self.heading.frame=NSMakeRect(24,524,792,28);self.heading.font=[NSFont systemFontOfSize:19 weight:NSFontWeightSemibold];[root addSubview:self.heading];
    self.target=[self menu:NSMakeRect(20,480,515,30)];self.target.target=self;self.target.action=@selector(select:);
    self.scope=[self menu:NSMakeRect(542,480,276,30)];
    [self.scope addItemsWithTitles:@[@"Approve once",@"Session · 1 hour",@"Always for this operation"]];
    self.account=[self menu:NSMakeRect(20,437,263,30)];self.slot=[self menu:NSMakeRect(285,437,230,30)];self.version=[self menu:NSMakeRect(516,437,302,30)];
    self.editor=[[NSScrollView alloc]initWithFrame:NSMakeRect(22,317,794,149)];
    self.entry=[self text:self.editor editable:YES];
    self.viewer=[[NSScrollView alloc]initWithFrame:NSMakeRect(22,100,794,205)];
    self.output=[self text:self.viewer editable:NO];
    self.status=[NSTextField labelWithString:@""];self.status.frame=NSMakeRect(24,15,790,22);self.status.textColor=NSColor.secondaryLabelColor;[root addSubview:self.status];
    self.buttons=[NSMutableArray array];
    for(int i=0;i<5;i++){NSButton *b=[NSButton buttonWithTitle:@"Action" target:self action:@selector(act:)];b.tag=i;b.frame=NSMakeRect(20+159*i,52,154,34);[root addSubview:b];[self.buttons addObject:b];}
#ifdef LINK_JOURNEY
    self.testRoot=NSProcessInfo.processInfo.environment[@"LINK_DESK_JOURNEY"];
    if(self.testRoot)[NSTimer scheduledTimerWithTimeInterval:.05 target:self selector:@selector(tick:) userInfo:nil repeats:YES];
#endif
    return self;
}
- (void)display:(id)value{
    NSString *s=pretty(value);
    if(s.length>32000)s=[[s substringToIndex:[s rangeOfComposedCharacterSequenceAtIndex:31999].location] stringByAppendingString:@"\n… Output limited to 32,000 characters."];
    self.output.string=s;[self.output scrollRangeToVisible:NSMakeRange(0,0)];
}
- (void)send:(NSString *)path body:(id)body complete:(void(^)(NSDictionary *))done{
    if(self.busy)return;
    self.busy=YES;self.status.stringValue=@"Working…";self.tabs.enabled=NO;self.target.enabled=NO;
    for(NSButton *b in self.buttons)b.enabled=NO;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED,0),^{
        NSDictionary *reply=request(path,body);
        dispatch_async(dispatch_get_main_queue(),^{
            self.busy=NO;self.tabs.enabled=YES;self.target.enabled=YES;
            for(NSButton *b in self.buttons)b.enabled=YES;
            if(!reply){self.status.stringValue=@"Gateway unavailable or request failed. Reload to check state. No automatic retry.";return;}
            self.status.stringValue=@"Ready";done(reply);
        });
    });
}
- (void)load:(id)sender{
    [self send:@"/v1/desk" body:nil complete:^(NSDictionary *r){self.state=r;[self tab:nil];}];
}
- (void)tab:(id)sender{
    NSInteger i=self.tabs.selectedSegment;
    self.heading.stringValue=@[@"Review pending requests",@"Deployments and linked accounts",@"Try a tool or run JavaScript",@"Gateway health and recent activity",@"Review updated operations"][i];
    self.rows=self.state[@[@"pending",@"apps",@"tools",@"servers",@"changes"][i]]?:@[];
    [self.target removeAllItems];
    if(i==2)[self.target addItemWithTitle:@"JavaScript · code mode"];
    for(NSDictionary *row in self.rows){
        NSString *name=row[@"path"]?:row[@"slug"]?:[NSString stringWithFormat:@"%@ · %@",row[@"target"],row[@"requestId"]];
        [self.target addItemWithTitle:name];
    }
    if(i==2&&self.selectedPath){[self.target selectItemWithTitle:self.selectedPath];self.selectedPath=nil;}
    self.target.hidden=i==3;self.scope.hidden=i!=0;
    self.account.hidden=self.slot.hidden=self.version.hidden=i!=1;
    self.editor.hidden=!(i==2||i==0);
    self.viewer.frame=NSMakeRect(22,100,794,i==1?325:(i==0||i==2?205:i==3?408:363));
    NSArray *names=@[@[@"Approve / submit",@"Decline",@"Cancel",@"Clear session",@"Clear all grants"],@[@"Link account",@"Unlink account",@"Roll back…"],@[@"Run",@"Review pending"],@[@"Refresh status"],@[@"Approve change",@"Block tool"]][i];
    for(NSButton *b in self.buttons){b.hidden=b.tag>=(NSInteger)names.count;if(!b.hidden)b.title=names[b.tag];}
    [self select:nil];
}
- (NSDictionary *)row{
    NSInteger n=self.target.indexOfSelectedItem-(self.tabs.selectedSegment==2);
    return n>=0&&n<(NSInteger)self.rows.count?self.rows[n]:nil;
}
- (void)select:(id)sender{
    self.confirm=nil;NSInteger i=self.tabs.selectedSegment;NSDictionary *row=[self row];
    self.entry.string=@"{}";
    if(i==0){
        self.scope.enabled=[row[@"status"] isEqual:@"approval-required"];[self.scope selectItemAtIndex:0];
        [self display:@{@"request":row?:@"No pending requests",@"remembered":self.state[@"grants"]?:@[]}];
        self.status.stringValue=@"Check the target and scope. For input requests, enter a JSON object above.";
    }else if(i==1){
        [self.account removeAllItems];[self.slot removeAllItems];[self.version removeAllItems];
        for(NSDictionary *a in self.state[@"accounts"])[self.account addItemWithTitle:[NSString stringWithFormat:@"%@ · %@",a[@"label"],a[@"id"]]];
        for(NSDictionary *r in row[@"requirements"])[self.slot addItemWithTitle:[NSString stringWithFormat:@"%@ · %@",r[@"scope"],r[@"name"]]];
        for(NSDictionary *d in row[@"deployments"])[self.version addItemWithTitle:d[@"id"]];
        self.buttons[2].title=@"Roll back…";
        [self display:row?:@"No deployed apps"];
    }else if(i==2){
        if(!row){self.entry.string=@"return await tools.search({query: 'list'})";[self display:@"Run code once. Reconnect never resubmits a request."];return;}
        [self send:@"/v1/tools/describe" body:@{@"paths":@[row[@"path"]]} complete:^(NSDictionary *r){[self display:r[@"items"]?:r];}];
    }else if(i==3){
        [self display:self.state[@"health"]];
    }else [self display:row?:@"No tool changes awaiting review."];
}
- (void)act:(NSButton *)button{
    NSInteger i=self.tabs.selectedSegment,n=button.tag;NSDictionary *r=[self row];if(self.busy)return;
    NSString *path=nil;NSDictionary *body=nil;BOOL reload=YES;
    if(i==3){[self load:nil];return;}
    if(i==2&&n==1){self.tabs.selectedSegment=0;[self load:nil];return;}
    if(i==0&&n>=3){path=@"/v1/approvals/grants";body=@{@"clear":n==3?@"session":@"all"};}
    else if(i==2&&!r){path=@"/v1/tools/execute";body=@{@"code":self.entry.string};reload=NO;}
    else if(!r){self.status.stringValue=@"Select a row first.";return;}
    else if(i==0||i==2){
        id v=[NSJSONSerialization JSONObjectWithData:[self.entry.string dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil];
        if(![v isKindOfClass:NSDictionary.class]&&n==0){self.status.stringValue=@"Invalid JSON. Enter an object.";return;}
        if(i==0){
            path=[@"/v1/approvals/" stringByAppendingString:r[@"requestId"]];
            body=@{@"action":@[@"accept",@"decline",@"cancel"][n],@"scope":@[@"once",@"session",@"always"][self.scope.indexOfSelectedItem],@"content":n==0?v:@{}};
        }else{
            path=@"/v1/tools/call";body=@{@"calls":@{@"path":r[@"path"],@"input":v}};reload=NO;
        }
    }else if(i==1){
        if(n==2){
            NSString *target=self.version.titleOfSelectedItem;
            if(!target||[target isEqual:r[@"active"]]){self.status.stringValue=@"Choose an earlier deployment.";return;}
            if(![self.confirm isEqual:target]){self.confirm=target;button.title=@"Confirm rollback";self.status.stringValue=[@"Confirm rollback to " stringByAppendingString:target];return;}
            path=[NSString stringWithFormat:@"/v1/apps/%@/rollback",r[@"slug"]];body=@{@"deployment":target};
        }else{
            if(self.slot.indexOfSelectedItem<0||self.account.indexOfSelectedItem<0){self.status.stringValue=@"Choose a requirement and an account.";return;}
            NSDictionary *a=self.state[@"accounts"][self.account.indexOfSelectedItem],*s=r[@"requirements"][self.slot.indexOfSelectedItem];
            path=n?@"/v1/accounts/unlink":@"/v1/accounts/link";
            body=@{@"app":r[@"slug"],@"scope":s[@"scope"],@"requirement":s[@"name"],@"account":a[@"id"]};
        }
    }else{
        path=@"/api/gateway/access";body=@{@"target":r[@"path"],@"action":n?@"block":@"approve",@"expected":r[@"override"]?:NSNull.null};
    }
    [self send:path body:body complete:^(NSDictionary *reply){
        if([reply[@"status"] isEqual:@"unavailable"]){[self display:@"Already resolved or expired. Reload to continue."];self.status.stringValue=@"No action taken.";return;}
        if(reply[@"error"]){[self display:reply[@"error"]];self.status.stringValue=@"Request failed. Check your selection.";return;}
        if(reload){[self load:nil];}else{
            [self display:reply];self.status.stringValue=reply[@"requestId"]?@"Paused. Choose Review pending to respond.":@"Finished. Nothing will re-run on reload.";
        }
    }];
}
#ifdef LINK_JOURNEY
- (void)tick:(id)sender{
    if(self.busy)return;
    NSString *cmd=[self.testRoot stringByAppendingPathComponent:@"action.json"];
    if(self.ticket){
        NSDictionary *result=@{@"ticket":self.ticket,@"text":self.output.string,@"status":self.status.stringValue,@"items":self.target.itemTitles,@"versions":self.version.itemTitles};
        [pretty(result) writeToFile:[self.testRoot stringByAppendingPathComponent:@"result.json"] atomically:YES encoding:NSUTF8StringEncoding error:nil];self.ticket=nil;
    }
    NSData *d=[NSData dataWithContentsOfFile:cmd];if(!d)return;
    NSDictionary *v=[NSJSONSerialization JSONObjectWithData:d options:0 error:nil];if(!v)return;
    [NSFileManager.defaultManager removeItemAtPath:cmd error:nil];self.ticket=v[@"ticket"];
    if(v[@"tab"]){self.tabs.selectedSegment=[v[@"tab"] integerValue];[self load:nil];return;}
    if(v[@"target"]){[self.target selectItemWithTitle:v[@"target"]];[self select:nil];return;}
    if(v[@"version"])[self.version selectItemWithTitle:v[@"version"]];
    if(v[@"input"])self.entry.string=v[@"input"];
    if(v[@"scope"])[self.scope selectItemAtIndex:[v[@"scope"] integerValue]];
    if(v[@"click"])[self.buttons[[v[@"click"] integerValue]] performClick:nil];
}
#endif
@end
void link_workspace(const char *selected){
    static Desk *desk;if(!desk)desk=[Desk new];
    if(selected){desk.selectedPath=[NSString stringWithUTF8String:selected];desk.tabs.selectedSegment=2;}
    [desk load:nil];
#ifdef LINK_JOURNEY
    if(desk.testRoot){[desk.window orderBack:nil];return;}
#endif
    [desk.window makeKeyAndOrderFront:nil];
}
