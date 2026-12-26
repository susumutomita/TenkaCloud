//! Elastic Compute Cloud: machines, and the network of a stack around them.
//!
//! The parts of a network belong to their stack and have no life of their own. What they say is
//! read when somebody wants to reach a machine: its subnet gives it a public name, the route of the
//! subnet leads to the Internet, and a security group lets the request in.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tenkacloud_core::js::sha256_hex;

use crate::access::{ACCOUNT, Call};
use crate::commands;
use crate::iam;
use crate::machines::Machine;
use crate::policy::Facts;
use crate::refusal::{Answer, refuse};
use crate::resources::{Declared, Kind, Planned, Resource};
use crate::ssm::parameter_arn;
use crate::store::Documents;
use crate::sts;
use crate::template::invalid;

pub(crate) const INSTANCE: &str = "AWS::EC2::Instance";
const VPC: &str = "AWS::EC2::VPC";
const SUBNET: &str = "AWS::EC2::Subnet";
const GATEWAY: &str = "AWS::EC2::InternetGateway";
const ATTACHMENT: &str = "AWS::EC2::VPCGatewayAttachment";
const TABLE: &str = "AWS::EC2::RouteTable";
const ROUTE: &str = "AWS::EC2::Route";
const ASSOCIATION: &str = "AWS::EC2::SubnetRouteTableAssociation";
const GROUP: &str = "AWS::EC2::SecurityGroup";

const EVERYWHERE: &str = "0.0.0.0/0";
/// The one image that machines here can start from, by the name of its public parameter.
const IMAGE: &str = "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-6.1-x86_64";
const MAX_USER_DATA: usize = 16 * 1024;
const MAX_INSTANCES: usize = 100;

/// Mebibytes of memory.
fn memory(instance_type: &str) -> Option<u32> {
    match instance_type {
        "t3.micro" => Some(1024),
        "t3.small" => Some(2048),
        _ => None,
    }
}

fn image_id() -> String {
    format!("ami-{}", &sha256_hex(IMAGE)[..17])
}

/// The value of a public parameter that names an image.
pub(crate) fn image(call: &Call<'_>, parameter: &str) -> Answer<String> {
    call.caller
        .check("ssm:GetParameters", &parameter_arn(call.region, parameter))?;
    if parameter != IMAGE {
        invalid!("This Simulator has only the image {IMAGE}, not {parameter}.");
    }
    Ok(image_id())
}

fn arn(region: &str, kind: &str, id: &str) -> String {
    let account = if kind == "image" { "" } else { ACCOUNT };
    format!("arn:aws:ec2:{region}:{account}:{kind}/{id}")
}

/// The first address and the length of a block that begins with its first address.
fn block(text: &str) -> Option<(Ipv4Addr, u8)> {
    let (address, prefix) = text.split_once('/')?;
    let (address, prefix) = (
        address.parse::<Ipv4Addr>().ok()?,
        prefix.parse::<u8>().ok()?,
    );
    let hosts = u32::MAX.checked_shr(prefix.into()).unwrap_or(0);
    (prefix <= 32 && u32::from(address) & hosts == 0).then_some((address, prefix))
}

fn within((address, prefix): (Ipv4Addr, u8), (outer, bits): (Ipv4Addr, u8)) -> bool {
    let hosts = u32::MAX.checked_shr(bits.into()).unwrap_or(0);
    prefix >= bits && u32::from(address) & !hosts == u32::from(outer)
}

fn text<'a>(resource: &'a Resource, name: &str) -> &'a str {
    let value = resource.properties.get(name);
    value.and_then(Value::as_str).unwrap_or_default()
}

/// A condition or a parameter gives a text where a template itself says it plainly.
fn truth(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(truth) => Some(*truth),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn on(resource: &Resource, name: &str) -> bool {
    let value = resource.properties.get(name);
    value.and_then(truth).unwrap_or(false)
}

fn find<'a>(resources: &'a [Resource], kind: &str, id: &str) -> Option<&'a Resource> {
    let mut resources = resources.iter();
    resources.find(|one| one.kind == kind && one.physical == id)
}

/// The part of this stack that a property names.
fn named<'a>(declared: &Declared<'a>, property: &str, kind: &str) -> Answer<&'a Resource> {
    let id = declared.text(property)?.unwrap_or_default();
    match find(declared.earlier, kind, id) {
        Some(found) => Ok(found),
        None => invalid!(
            "{property} of {} is not a {kind} of this stack.",
            declared.logical
        ),
    }
}

fn flag(declared: &Declared<'_>, property: &str) -> Answer<()> {
    match declared.properties.get(property) {
        Some(value) if truth(value).is_none() => {
            invalid!("{property} of {} is not true or false.", declared.logical)
        }
        _ => Ok(()),
    }
}

fn cidr(declared: &Declared<'_>, property: &str) -> Answer<(Ipv4Addr, u8)> {
    match declared.text(property)?.and_then(block) {
        Some(block) => Ok(block),
        None => invalid!(
            "{property} of {} is not a block of addresses.",
            declared.logical
        ),
    }
}

/// How large a VPC or a subnet can be.
fn sized(declared: &Declared<'_>) -> Answer<(Ipv4Addr, u8)> {
    let block = cidr(declared, "CidrBlock")?;
    if !(16..=28).contains(&block.1) {
        invalid!(
            "The network of {} is not from /16 to /28.",
            declared.logical
        );
    }
    Ok(block)
}

fn vpc(declared: &Declared<'_>) -> Answer<Planned> {
    sized(declared)?;
    flag(declared, "EnableDnsHostnames")?;
    flag(declared, "EnableDnsSupport")?;
    let block = declared.text("CidrBlock")?.unwrap_or_default();
    Ok(Planned::new("").attribute("CidrBlock", block.to_owned()))
}

/// The only zone of a region.
fn zone(region: &str) -> String {
    format!("{region}a")
}

fn subnet(declared: &Declared<'_>) -> Answer<Planned> {
    let vpc = named(declared, "VpcId", VPC)?;
    let outer = block(text(vpc, "CidrBlock"));
    if !outer.is_some_and(|outer| sized(declared).is_ok_and(|block| within(block, outer))) {
        invalid!("The network of {} is not in its VPC.", declared.logical);
    }
    flag(declared, "MapPublicIpOnLaunch")?;
    let zone = zone(declared.region);
    if declared
        .text("AvailabilityZone")?
        .is_some_and(|given| given != zone)
    {
        invalid!("This Simulator has only the Availability Zone {zone}.");
    }
    Ok(Planned::new("").attribute("AvailabilityZone", zone))
}

fn attachment(declared: &Declared<'_>) -> Answer<Planned> {
    let vpc = named(declared, "VpcId", VPC)?;
    named(declared, "InternetGatewayId", GATEWAY)?;
    Ok(Planned::new(&format!("IGW|{}", vpc.physical)))
}

fn table(declared: &Declared<'_>) -> Answer<Planned> {
    named(declared, "VpcId", VPC)?;
    Ok(Planned::new(""))
}

fn route(declared: &Declared<'_>) -> Answer<Planned> {
    let table = named(declared, "RouteTableId", TABLE)?;
    named(declared, "GatewayId", GATEWAY)?;
    cidr(declared, "DestinationCidrBlock")?;
    let to = declared.text("DestinationCidrBlock")?.unwrap_or_default();
    Ok(Planned::new(&format!("{}|{to}", table.physical)))
}

fn association(declared: &Declared<'_>) -> Answer<Planned> {
    let table = named(declared, "RouteTableId", TABLE)?;
    let subnet = named(declared, "SubnetId", SUBNET)?;
    if text(table, "VpcId") != text(subnet, "VpcId") {
        invalid!("{} joins parts of two networks.", declared.logical);
    }
    Ok(Planned::new(""))
}

/// Which ports of TCP a rule opens, and to whom.
fn rule(rule: &Value) -> Option<(std::ops::RangeInclusive<u16>, &str)> {
    let members = rule.as_object()?;
    let known = ["IpProtocol", "FromPort", "ToPort", "CidrIp", "Description"];
    let member = |name: &str| members.get(name).and_then(Value::as_str);
    let port = |name: &str| member(name)?.parse::<u16>().ok();
    let ports = match member("IpProtocol")? {
        "-1" => 0..=u16::MAX,
        "tcp" | "6" => port("FromPort")?..=port("ToPort")?,
        _ => return None,
    };
    let from = member("CidrIp").filter(|from| block(from).is_some())?;
    let all = members.keys().all(|name| known.contains(&name.as_str()));
    (all && !ports.is_empty()).then_some((ports, from))
}

fn group(declared: &Declared<'_>) -> Answer<Planned> {
    let vpc = named(declared, "VpcId", VPC)?;
    if declared.text("GroupDescription")?.is_none_or(str::is_empty) {
        invalid!("{} needs a GroupDescription.", declared.logical);
    }
    let rules = declared.list("SecurityGroupIngress")?;
    if let Some(other) = rules.iter().find(|one| rule(one).is_none()) {
        invalid!(
            "This Simulator supports only rules for TCP ports and IPv4 addresses, not {other} of {}.",
            declared.logical
        );
    }
    Ok(Planned::new("").attribute("VpcId", vpc.physical.clone()))
}

/// An action, which it only takes when a property is there, and the properties that name what else
/// it is done to besides the part itself.
type Step = (&'static str, Option<&'static str>, &'static [&'static str]);

/// One kind of part of a network.
pub(crate) struct Part {
    kind: &'static str,
    /// As ARNs name it, and the beginning of its IDs; nothing for a bond between other parts.
    named: Option<(&'static str, &'static str)>,
    /// The attribute with its ID.
    id: &'static str,
    properties: &'static [&'static str],
    plan: fn(&Declared<'_>) -> Answer<Planned>,
    create: &'static [Step],
    delete: &'static [Step],
}

const TAGS: Step = ("CreateTags", Some("Tags"), &[]);

static PARTS: [Part; 8] = [
    Part {
        kind: VPC,
        named: Some(("vpc", "vpc")),
        id: "VpcId",
        properties: &[
            "CidrBlock",
            "EnableDnsHostnames",
            "EnableDnsSupport",
            "Tags",
        ],
        plan: vpc,
        create: &[
            ("CreateVpc", None, &[]),
            ("ModifyVpcAttribute", Some("EnableDnsHostnames"), &[]),
            ("ModifyVpcAttribute", Some("EnableDnsSupport"), &[]),
            TAGS,
        ],
        delete: &[("DeleteVpc", None, &[])],
    },
    Part {
        kind: SUBNET,
        named: Some(("subnet", "subnet")),
        id: "SubnetId",
        properties: &[
            "VpcId",
            "CidrBlock",
            "AvailabilityZone",
            "MapPublicIpOnLaunch",
            "Tags",
        ],
        plan: subnet,
        create: &[
            ("CreateSubnet", None, &["VpcId"]),
            ("ModifySubnetAttribute", Some("MapPublicIpOnLaunch"), &[]),
            TAGS,
        ],
        delete: &[("DeleteSubnet", None, &[])],
    },
    Part {
        kind: GATEWAY,
        named: Some(("internet-gateway", "igw")),
        id: "InternetGatewayId",
        properties: &["Tags"],
        plan: |_| Ok(Planned::new("")),
        create: &[("CreateInternetGateway", None, &[]), TAGS],
        delete: &[("DeleteInternetGateway", None, &[])],
    },
    Part {
        kind: ATTACHMENT,
        named: None,
        id: "",
        properties: &["VpcId", "InternetGatewayId"],
        plan: attachment,
        create: &[(
            "AttachInternetGateway",
            None,
            &["InternetGatewayId", "VpcId"],
        )],
        delete: &[(
            "DetachInternetGateway",
            None,
            &["InternetGatewayId", "VpcId"],
        )],
    },
    Part {
        kind: TABLE,
        named: Some(("route-table", "rtb")),
        id: "RouteTableId",
        properties: &["VpcId", "Tags"],
        plan: table,
        create: &[("CreateRouteTable", None, &["VpcId"]), TAGS],
        delete: &[("DeleteRouteTable", None, &[])],
    },
    Part {
        kind: ROUTE,
        named: None,
        id: "",
        properties: &["RouteTableId", "DestinationCidrBlock", "GatewayId"],
        plan: route,
        create: &[("CreateRoute", None, &["RouteTableId"])],
        delete: &[("DeleteRoute", None, &["RouteTableId"])],
    },
    Part {
        kind: ASSOCIATION,
        named: None,
        id: "Id",
        properties: &["RouteTableId", "SubnetId"],
        plan: association,
        create: &[("AssociateRouteTable", None, &["RouteTableId", "SubnetId"])],
        delete: &[(
            "DisassociateRouteTable",
            None,
            &["RouteTableId", "SubnetId"],
        )],
    },
    Part {
        kind: GROUP,
        named: Some(("security-group", "sg")),
        id: "GroupId",
        properties: &[
            "GroupDescription",
            "GroupName",
            "SecurityGroupIngress",
            "VpcId",
            "Tags",
        ],
        plan: group,
        create: &[
            ("CreateSecurityGroup", None, &["VpcId"]),
            (
                "AuthorizeSecurityGroupIngress",
                Some("SecurityGroupIngress"),
                &[],
            ),
            TAGS,
        ],
        delete: &[("DeleteSecurityGroup", None, &[])],
    },
];

pub(crate) fn part(kind: &str) -> Option<&'static Part> {
    PARTS.iter().find(|part| part.kind == kind)
}

impl Kind for Part {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(self.properties)?;
        tagged(declared)?;
        let mut planned = (self.plan)(declared)?;
        if planned.physical.is_empty() {
            let prefix = self.named.map_or("rtbassoc", |(_, prefix)| prefix);
            planned.physical = declared.id(prefix);
        }
        let id = planned.physical.clone();
        Ok(match self.id {
            "" => planned,
            name => planned.attribute(name, id),
        })
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let steps = if deleting { self.delete } else { self.create };
        let taken = |step: &&Step| {
            let (_, when, _) = step;
            when.is_none_or(|name| resource.properties.contains_key(name))
        };
        let mut actions = Vec::new();
        for (action, _, others) in steps.iter().filter(taken) {
            let own = self
                .named
                .map(|(kind, _)| arn(region, kind, &resource.physical));
            let others = others.iter().filter_map(|property| {
                let mut parts = PARTS.iter();
                let (kind, _) = parts.find(|part| part.id == *property)?.named?;
                Some(arn(region, kind, text(resource, property)))
            });
            let on = |arn| (format!("ec2:{action}"), arn);
            actions.extend(own.into_iter().chain(others).map(on));
        }
        actions
    }

    fn create(
        &self,
        _: &Call<'_>,
        _: &Resource,
        _: &[Resource],
        _: &mut Documents<'_>,
    ) -> Answer<()> {
        Ok(())
    }
    fn delete(&self, _: &Call<'_>, _: &Resource, _: &mut Documents<'_>) -> Answer<()> {
        Ok(())
    }
}

fn tags(resource: &Map<String, Value>) -> Option<BTreeMap<String, String>> {
    let Some(tags) = resource.get("Tags") else {
        return Some(BTreeMap::new());
    };
    let pair = |tag: &Value| {
        let member = |name: &str| tag.get(name).and_then(Value::as_str).map(str::to_owned);
        Some((member("Key")?, member("Value")?))
    };
    tags.as_array()?.iter().map(pair).collect()
}

fn tagged(declared: &Declared<'_>) -> Answer<()> {
    match tags(declared.properties) {
        Some(tags) if tags.len() <= 50 => Ok(()),
        _ => invalid!(
            "The tags of {} are not up to 50 pairs of Key and Value.",
            declared.logical
        ),
    }
}

/// A machine of a stack.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Instance {
    pub id: String,
    pub region: String,
    /// Empty when nobody outside can address it.
    public_name: String,
    private_name: String,
    ip: Ipv4Addr,
    prefix: u8,
    instance_type: String,
    user_data: String,
    tags: BTreeMap<String, String>,
}

pub(crate) const INSTANCES: &str = "instance/";

fn key(id: &str) -> String {
    format!("{INSTANCES}{id}")
}

impl Instance {
    pub fn find(documents: &Documents<'_>, id: &str) -> Answer<Option<Self>> {
        documents.get(&key(id))
    }
    pub fn arn(&self) -> String {
        arn(&self.region, "instance", &self.id)
    }
    /// What conditions of policies can ask about its tags.
    pub fn facts(&self) -> Facts {
        let tags = self.tags.iter();
        tags.flat_map(|(key, value)| {
            let fact = |prefix: &str| (format!("{prefix}:ResourceTag/{key}"), value.clone());
            [fact("aws"), fact("ssm")]
        })
        .collect()
    }

    pub fn machine(&self) -> Answer<Machine> {
        let metadata = [
            ("ami-id", image_id()),
            ("hostname", self.private_name.clone()),
            ("instance-id", self.id.clone()),
            ("instance-type", self.instance_type.clone()),
            ("local-hostname", self.private_name.clone()),
            ("local-ipv4", self.ip.to_string()),
            ("placement/availability-zone", zone(&self.region)),
            ("placement/region", self.region.clone()),
            ("public-hostname", self.public_name.clone()),
        ];
        let known = metadata.into_iter().filter(|(_, value)| !value.is_empty());
        let user_data = STANDARD.decode(&self.user_data);
        let memory_mib = memory(&self.instance_type);
        let (Ok(user_data), Some(memory_mib)) = (user_data, memory_mib) else {
            refuse!(
                500,
                "InternalFailure",
                "The record of {} is damaged.",
                self.id
            );
        };
        Ok(Machine {
            id: self.id.clone(),
            memory_mib,
            ip: self.ip,
            prefix: self.prefix,
            host_name: self.private_name.clone(),
            user_data,
            metadata: known
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        })
    }
}

/// The machine of the stack that has this public name.
pub(crate) fn host<'a>(resources: &'a [Resource], name: &str) -> Option<&'a str> {
    let named = |one: &&Resource| {
        let known = one.attributes.get("PublicDnsName");
        one.kind == INSTANCE && !name.is_empty() && known.is_some_and(|known| known == name)
    };
    let mut resources = resources.iter();
    resources.find(named).map(|one| one.physical.as_str())
}

/// Whether a request from anywhere on the Internet gets to this port of a machine of the stack.
pub(crate) fn open(resources: &[Resource], id: &str, port: u16) -> bool {
    let Some(instance) = find(resources, INSTANCE, id) else {
        return false;
    };
    let subnet = text(instance, "SubnetId");
    let Some(vpc) = find(resources, SUBNET, subnet).map(|subnet| text(subnet, "VpcId")) else {
        return false;
    };
    let table = resources
        .iter()
        .find(|one| one.kind == ASSOCIATION && text(one, "SubnetId") == subnet)
        .map(|one| text(one, "RouteTableId"));
    let attached = |gateway: &str| {
        resources.iter().any(|one| {
            one.kind == ATTACHMENT
                && text(one, "VpcId") == vpc
                && text(one, "InternetGatewayId") == gateway
        })
    };
    let routed = resources.iter().any(|one| {
        one.kind == ROUTE
            && Some(text(one, "RouteTableId")) == table
            && text(one, "DestinationCidrBlock") == EVERYWHERE
            && attached(text(one, "GatewayId"))
    });
    let list = |resource: &Resource, name: &str| {
        let list = resource.properties.get(name).and_then(Value::as_array);
        list.cloned().unwrap_or_default()
    };
    let allowed = list(instance, "SecurityGroupIds").iter().any(|group| {
        let group = find(resources, GROUP, group.as_str().unwrap_or_default());
        let rules = group.map(|group| list(group, "SecurityGroupIngress"));
        rules.unwrap_or_default().iter().any(|one| {
            rule(one).is_some_and(|(ports, from)| from == EVERYWHERE && ports.contains(&port))
        })
    });
    routed && allowed
}

pub(crate) struct Instances;

impl Kind for Instances {
    fn plan(&self, declared: &Declared<'_>) -> Answer<Planned> {
        declared.only(&[
            "ImageId",
            "InstanceType",
            "IamInstanceProfile",
            "SubnetId",
            "SecurityGroupIds",
            "UserData",
            "Tags",
        ])?;
        tagged(declared)?;
        let logical = declared.logical;
        if declared.text("ImageId")? != Some(&image_id()) {
            invalid!("This Simulator has only the image {IMAGE}, not that of {logical}.");
        }
        let instance_type = declared.text("InstanceType")?.unwrap_or_default();
        if memory(instance_type).is_none() {
            invalid!("This Simulator has only the instance types t3.micro and t3.small.");
        }
        let data = declared.text("UserData")?.unwrap_or_default();
        if !STANDARD
            .decode(data)
            .is_ok_and(|data| data.len() <= MAX_USER_DATA)
        {
            invalid!("UserData of {logical} is not Base64 of up to {MAX_USER_DATA} bytes.");
        }
        let subnet = named(declared, "SubnetId", SUBNET)?;
        let vpc = text(subnet, "VpcId");
        let own = |group: &Value| {
            let group = find(declared.earlier, GROUP, group.as_str().unwrap_or_default());
            group.is_some_and(|group| text(group, "VpcId") == vpc)
        };
        let groups = declared.list("SecurityGroupIds")?;
        if !(1..=5).contains(&groups.len()) || !groups.iter().all(own) {
            invalid!("{logical} needs one to five security groups of its VPC.");
        }
        let near = |one: &Resource| {
            let subnet = find(declared.earlier, SUBNET, text(one, "SubnetId"));
            one.kind == INSTANCE && subnet.is_some_and(|subnet| text(subnet, "VpcId") == vpc)
        };
        if declared.earlier.iter().any(near) {
            invalid!("This Simulator does not connect the machines of a VPC, so it has one only.");
        }
        let Some((first, _)) = block(text(subnet, "CidrBlock")) else {
            invalid!("The network of {logical} has no addresses.");
        };
        // AWS keeps the first four addresses of a subnet for itself.
        let ip = Ipv4Addr::from(u32::from(first) + 4);
        let region = declared.region;
        let id = declared.id("i");
        let public = on(subnet, "MapPublicIpOnLaunch")
            && find(declared.earlier, VPC, vpc).is_some_and(|vpc| on(vpc, "EnableDnsHostnames"));
        // A name that nobody else can ever have, so that it leads nobody to a real machine.
        let name = match id.strip_prefix("i-") {
            Some(own) if public => format!("ec2-{own}.{region}.compute.simulator.invalid"),
            _ => String::new(),
        };
        let private = format!(
            "ip-{}.{region}.compute.internal",
            ip.to_string().replace('.', "-")
        );
        Ok(Planned::new(&id)
            .attribute("AvailabilityZone", zone(region))
            .attribute("InstanceId", id)
            .attribute("PrivateDnsName", private)
            .attribute("PrivateIp", ip.to_string())
            .attribute("PublicDnsName", name))
    }

    fn actions(&self, region: &str, resource: &Resource, deleting: bool) -> Vec<(String, String)> {
        let own = arn(region, "instance", &resource.physical);
        if deleting {
            return vec![("ec2:TerminateInstances".to_owned(), own)];
        }
        let groups = resource.properties.get("SecurityGroupIds");
        let groups = groups.and_then(Value::as_array).into_iter().flatten();
        let groups = groups.filter_map(Value::as_str);
        let tagged = resource.properties.contains_key("Tags");
        let tagged = tagged.then(|| ("ec2:CreateTags".to_owned(), own.clone()));
        let mut needed = vec![
            own,
            arn(region, "image", text(resource, "ImageId")),
            arn(region, "subnet", text(resource, "SubnetId")),
            arn(region, "network-interface", "*"),
            arn(region, "volume", "*"),
        ];
        needed.extend(groups.map(|group| arn(region, "security-group", group)));
        let run = |arn| ("ec2:RunInstances".to_owned(), arn);
        needed.into_iter().map(run).chain(tagged).collect()
    }

    fn create(
        &self,
        call: &Call<'_>,
        resource: &Resource,
        earlier: &[Resource],
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        if call.machines.is_none() {
            invalid!("This Simulator runs no machines.");
        }
        if documents.count(INSTANCES) >= MAX_INSTANCES {
            refuse!(400, "InstanceLimitExceeded", "There are too many machines.");
        }
        let profile = text(resource, "IamInstanceProfile");
        if !profile.is_empty() {
            let Some(role) = iam::profile(documents, profile)? else {
                invalid!("There is no instance profile {profile}.");
            };
            let role = iam::role_arn(&role);
            call.caller.check("iam:PassRole", &role)?;
            if sts::service(documents, &role, "ec2.amazonaws.com", &resource.physical)?.is_none() {
                invalid!("EC2 cannot assume the role of the instance profile {profile}.");
            }
        }
        let attribute = |name: &str| resource.attributes.get(name).cloned().unwrap_or_default();
        let subnet = find(earlier, SUBNET, text(resource, "SubnetId"));
        let network = subnet.and_then(|subnet| block(text(subnet, "CidrBlock")));
        let ip = attribute("PrivateIp").parse();
        let (Some((_, prefix)), Ok(ip)) = (network, ip) else {
            invalid!("{} has no network.", resource.logical);
        };
        let instance = Instance {
            id: resource.physical.clone(),
            region: call.region.to_owned(),
            public_name: attribute("PublicDnsName"),
            private_name: attribute("PrivateDnsName"),
            ip,
            prefix,
            instance_type: text(resource, "InstanceType").to_owned(),
            user_data: text(resource, "UserData").to_owned(),
            tags: tags(&resource.properties).unwrap_or_default(),
        };
        documents.put(key(&instance.id), &instance)
    }

    fn delete(
        &self,
        _: &Call<'_>,
        resource: &Resource,
        documents: &mut Documents<'_>,
    ) -> Answer<()> {
        documents.remove(&key(&resource.physical));
        documents.remove_all(&commands::of(&resource.physical));
        Ok(())
    }
}
